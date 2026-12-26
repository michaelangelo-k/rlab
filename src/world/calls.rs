use super::*;

impl World<'_> {
    pub(super) fn admit(&mut self, id: Id, source: usize) {
        let pod = &mut self.k.pods[source];
        if !pod.sampled {
            pod.sampled = true;
            self.k.sampled.push(source);
        }
        pod.busy += 1;
        if let Some(o) = &mut self.obs {
            o.bucket.replicas[source].admitted += 1;
        }
        pod.peak = pod.peak.max(pod.busy);
        let actor = pod.actor;
        let r = self.k.jobs.live(id);
        r.state = State::Running;
        let route = r.route;
        let key = r.key;
        let (local, lead) = if let Some(fit) = &self.s.timing {
            r.timing.admitted = self.k.now;
            fit.schedule(route, r.timing.draw)
                .unwrap_or_else(|| (self.m.routes[route].latency.sample(Self::mix(key ^ 1)), 0))
        } else {
            (self.m.routes[route].latency.sample(Self::mix(key ^ 1)), 0)
        };
        let (work, lead) = match self.k.effects[actor] {
            Some(Effect::LatencyMultiplier(n)) => (local * n, lead * n),
            Some(Effect::ExtraMs(ms)) => {
                let fraction = self
                    .s
                    .timing
                    .as_ref()
                    .filter(|_| self.m.routes[route].measurement.is_some())
                    .map_or(0, |f| f.lead(route));
                (local + ms, lead + ms * fraction / 100)
            }
            _ => (local, lead),
        };
        r.timing.lead = lead;
        // Decide multiplicities once on admission. Reserve even blocked
        // answers now, so local completion cannot bypass a dependency.
        let gates = &self.s.gates[route];
        for (step, &call) in self.s.calls[route].iter().enumerate() {
            let count = if call.probability_ppm == 1_000_000 {
                call.count
            } else {
                (0..call.count)
                    .filter(|&copy| {
                        ((Self::mix(key ^ 2 ^ Self::mix(((step as u64) << 32) | copy as u64))
                            as u128
                            * 1_000_000)
                            >> 64)
                            < call.probability_ppm as u128
                    })
                    .count()
            };
            let r = self.k.jobs.live(id);
            let first_slot = r.children.len();
            r.children.resize(first_slot + count, None);
            r.remaining += count;
            self.k.reserved += count;
            let progress = Progress {
                first_slot,
                outstanding: count,
                blocked_by: gates.get(step).map_or(0, |g| g.prerequisites),
            };
            if !gates.is_empty() {
                r.steps.push(progress);
                self.k.reserved += 1;
            }
            if progress.blocked_by == 0 {
                self.schedule_step(id, step, progress, lead);
            }
        }
        self.later(self.k.now + work, Action::Work(id));
    }

    fn schedule_step(&mut self, parent: Id, step: usize, progress: Progress, delay: Tick) {
        let r = self.k.jobs.live(parent);
        let source = r.pod.unwrap();
        let call = self.s.calls[r.route][step];
        for slot in progress.first_slot..progress.first_slot + progress.outstanding {
            self.later(
                self.k.now + delay,
                Action::Launch(Branch {
                    parent,
                    source,
                    step,
                    slot,
                    copy: slot - progress.first_slot,
                    call: Destination {
                        target: call.target,
                        connection: call.connection,
                    },
                    attempt: 1,
                }),
            );
        }
    }

    fn answer(&mut self, parent: Id, step: usize) {
        let r = self.k.jobs.live(parent);
        r.remaining -= 1;
        if self.probe.is_some() && r.remaining == 0 {
            r.timing.joined = Some(self.k.now);
        }
        if r.remaining == 0 && r.local_done {
            self.end(parent, End::Success);
            return;
        }
        let Some(progress) = r.steps.get_mut(step) else {
            return;
        };
        progress.outstanding -= 1;
        if progress.outstanding > 0 {
            return;
        }
        for &next in &self.s.gates[r.route][step].unlocks {
            let gate = &mut self.k.jobs.live(parent).steps[next];
            gate.blocked_by -= 1;
            if gate.blocked_by == 0 {
                let ready = *gate;
                self.schedule_step(parent, next, ready, 0);
            }
        }
    }

    // A caller can stop waiting before its receiver stops working. A
    // propagated deadline runs at the receiver even if it ignores disconnects.
    pub(super) fn disconnect(&mut self, id: Id, reason: End) {
        let Some(r) = self.k.jobs.get(id) else {
            return;
        };
        if r.detached.is_some() {
            // Only a previously forwarded deadline can still expire here.
            if r.receiver_deadline == Some(self.k.now) {
                self.end(id, End::Cancelled);
            }
            return;
        }
        let cancel_at = match self.m.routes[r.route].on_disconnect {
            Disconnect::Continue => None,
            Disconnect::Cancel => Some(
                self.k.now
                    + r.parent.map_or(0, |b| {
                        self.m.actors[self.k.pods[b.source].actor].connections[b.call.connection]
                            .cancel_ms
                    }),
            ),
        };
        if !matches!(r.state, State::Queued | State::Running)
            || cancel_at == Some(self.k.now)
            || r.receiver_deadline == Some(self.k.now)
        {
            self.end(id, reason);
            return;
        }
        let (root, route, start, parent) = (r.root, r.route, r.start, r.parent);
        let r = self.k.jobs.live(id);
        r.timing.expired = reason == End::Deadline;
        r.detached = Some(Detached {
            since: self.k.now,
            cancel_at,
        });
        r.deadline = None;
        if let Some(t) = cancel_at {
            self.timer(t, Timer::Cancel(id));
        }
        self.k.stats[route].detached += 1;
        if let Some(o) = &mut self.obs {
            o.bucket.routes[route].detached += 1;
            o.event(self.m, self.k.now, route, "detached", id.serial, root);
        }
        self.outcome(id, root, route, start, parent, reason);
    }

    pub(super) fn end(&mut self, id: Id, reason: End) {
        // Stale deadline and work messages cannot finish a replacement job.
        let Some(req) = self.k.jobs.take(id) else {
            return;
        };
        // A detached receiver can outlive its caller-visible outcome.
        // Finish a traced operation only when the arena releases its slot.
        if let Some(t) = self
            .obs
            .as_mut()
            .and_then(|o| o.trace.as_mut())
            .filter(|t| t.root == req.root)
        {
            t.finish();
        }
        if let Some(probe) = &mut self.probe
            && let Some(measurement) = &self.m.routes[req.route].measurement
        {
            let mut clock = req.timing;
            let now = req.detached.map_or(self.k.now, |d| d.since);
            let expired = clock.expired || reason == End::Deadline;
            // A timeout is a censored observation only if this exact rank
            // was expected to reach the cap at the measurement boundary.
            let origin = match measurement.boundary {
                timing::Boundary::Server => clock.arrived,
                timing::Boundary::Client => req.start,
                timing::Boundary::Handler => clock.admitted,
            };
            clock.expired = expired
                && clock.admitted <= now
                && matches!(req.state, State::Running)
                && self
                    .s
                    .timing
                    .as_ref()
                    .unwrap()
                    .at_cap(req.route, clock.draw, now - origin);
            probe.observe(
                req.route,
                measurement.boundary,
                req.start,
                now,
                &clock,
                reason == End::Success && req.detached.is_none(),
            );
        }
        self.k.reserved -= req.children.len() + req.steps.len();
        for child in req.children.iter().flatten() {
            self.disconnect(*child, End::Cancelled);
        }
        self.k.lifetime += (self.k.now - req.start) as u128;
        if let Some(detached) = req.detached {
            // The caller has already received a result and may have retried.
            // Discard the abandoned session, even on a late success.
            if let Some(o) = &mut self.obs {
                count(
                    &mut o.bucket.routes[req.route].detached_ms,
                    self.k.now - detached.since,
                );
                o.event(
                    self.m, self.k.now, req.route, "released", id.serial, req.root,
                );
            }
            self.k.stats[req.route].detached_ms += self.k.now - detached.since;
            self.release(&req, End::Cancelled);
            return;
        }
        let reason = match (reason, self.m.routes[req.route].response_class()) {
            (End::Success, Some(HttpClass::ClientError)) => End::Http4xx,
            (End::Success, Some(HttpClass::ServerError)) => End::Http5xx,
            _ => reason,
        };
        self.release(&req, reason);
        self.outcome(id, req.root, req.route, req.start, req.parent, reason);
    }

    fn outcome(
        &mut self,
        id: Id,
        root: u64,
        route: usize,
        start: Tick,
        parent: Option<Branch>,
        reason: End,
    ) {
        let ok = reason == End::Success;
        let elapsed = self.k.now - start;
        if let Some(o) = &mut self.obs {
            let row = &mut o.bucket.routes[route];
            let status = match reason {
                End::Success => match self.m.routes[route].response_class() {
                    None => "ok",
                    Some(HttpClass::Redirect) => "3xx",
                    Some(HttpClass::Ok) => "2xx",
                    Some(HttpClass::ServerError | HttpClass::ClientError) => {
                        unreachable!("mapped HTTP error")
                    }
                },
                End::Deadline => "timeout",
                _ => reason.label(),
            };
            if let Some(n) = row.outcomes.get_mut(status) {
                *n += 1;
            } else {
                row.outcomes.insert(status.into(), 1);
            }
            if ok {
                count(&mut row.latency, elapsed);
            }
            if !ok && parent.is_none() {
                o.bucket.failed += 1;
            }
            if !ok || o.detailed {
                o.event(self.m, self.k.now, route, status, id.serial, root);
            }
        }
        let stats = &mut self.k.stats[route];
        stats.samples.record(ok, elapsed);
        if !ok {
            *stats.reasons.entry(reason.label().to_owned()).or_default() += 1;
        }
        self.k.windows.record(route, start, ok, elapsed);
        let name = &self.m.routes[route].name;
        if reason == End::Deadline {
            self.k.findings.fail(
                format!("latency_below_timeout {name}"),
                Some(self.k.now),
                || {
                    format!(
                        "Operation #{} reached its deadline after {elapsed}ms",
                        id.serial
                    )
                },
            );
        }
        if self.replay == Some(self.k.now) && !ok {
            self.note(|| {
                format!(
                    "#{} {name} {} after {elapsed}ms (root #{})",
                    id.serial,
                    reason.label(),
                    root
                )
            });
        }
        let Some(mut branch) = parent else {
            self.k.returned += 1;
            self.k.failed_requests += u64::from(!ok);
            return;
        };
        if reason == End::Cancelled {
            return;
        }
        let parent = branch.parent;
        let r = self.k.jobs.live(parent);
        r.children[branch.slot] = None;
        if ok {
            self.answer(parent, branch.step);
        } else {
            let conn = &self.m.actors[self.k.pods[branch.source].actor].connections
                [branch.call.connection];
            if reason != End::Http4xx && branch.attempt < conn.retry.max_attempts {
                let delay = conn.retry.delay_ms(
                    branch.attempt,
                    Self::mix(Self::branch_key(r.key, branch) ^ 4),
                );
                if let Some(o) = &mut self.obs {
                    count(&mut o.bucket.routes[route].backoff, delay);
                }
                branch.attempt += 1;
                self.later(self.k.now + delay, Action::Launch(branch));
            } else {
                self.end(parent, End::Downstream)
            }
        }
    }
}
