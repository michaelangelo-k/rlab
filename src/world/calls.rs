use super::*;

impl World<'_> {
    pub(super) fn admit(&mut self, id: Id, source: usize) -> Result<(), String> {
        self.k.change(source);
        let cap = self.capacity(source);
        let pod = &mut self.k.pods[source];
        pod.busy += 1;
        if let Some(o) = &mut self.obs {
            let replica = &mut o.bucket.replicas[source];
            replica.admitted += 1;
            replica.busy.touch(self.k.now, pod.busy, cap);
        }
        pod.peak = pod.peak.max(pod.busy);
        let actor = pod.actor;
        let r = self.k.jobs.live(id);
        r.state = State::Running;
        let route = r.route;
        let key = r.key;
        let (processing, lead) = if let Some(fit) = &self.s.timing {
            r.timing.admitted = self.k.now;
            fit.schedule(route, r.timing.draw, r.timing.inherited)
                .ok_or("missing fitted response schedule for admitted route")?
        } else {
            (self.m.routes[route].latency.sample(Self::mix(key ^ 1)), 0)
        };
        let (work, lead) = match self.k.effects[actor] {
            Some(Effect::LatencyMultiplier(n)) => {
                (processing.saturating_mul(n), lead.saturating_mul(n))
            }
            Some(Effect::ExtraPs(extra)) => {
                let fraction = self.s.timing.as_ref().map_or(0, |f| f.lead(route));
                (
                    processing.saturating_add(extra),
                    lead.saturating_add((u128::from(extra) * u128::from(fraction) / 100) as u64),
                )
            }
            _ => (processing, lead),
        };
        r.timing.lead = lead;
        // Decide multiplicities once on admission. Reserve even blocked
        // answers now, so local completion cannot bypass a dependency.
        let gates = &self.s.gates[route];
        for (step, &call) in self.s.calls[route].iter().enumerate() {
            let r = self.k.jobs.live(id);
            let first_slot = r.children.len();
            if call.probability_ppm == 1_000_000 {
                r.children.extend((0..call.count).map(Answer::Selected));
            } else {
                for copy in 0..call.count {
                    let draw = Self::mix(key ^ branch_salt(call.key, copy, 0));
                    if ((draw as u128 * 1_000_000) >> 64) < call.probability_ppm as u128 {
                        r.children.push(Answer::Selected(copy));
                    }
                }
            }
            let count = r.children.len() - first_slot;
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
        self.later(self.k.now.saturating_add(work), Action::Work(id));
        Ok(())
    }

    fn schedule_step(&mut self, parent: Id, step: usize, progress: Progress, delay: Time) {
        let r = self.k.jobs.live(parent);
        let source = r.pod.unwrap();
        let call = self.s.calls[r.route][step];
        for slot in progress.first_slot..progress.first_slot + progress.outstanding {
            let Answer::Selected(copy) = self.k.jobs.get(parent).unwrap().children[slot] else {
                unreachable!("call scheduled twice")
            };
            self.later(
                self.k.now.saturating_add(delay),
                Action::Launch(Branch {
                    parent,
                    source,
                    step,
                    slot,
                    copy,
                    call: Destination {
                        key: call.key,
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
        if r.remaining == 0 && r.processing_complete {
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
            Disconnect::Cancel => Some(self.k.now.saturating_add(r.parent.map_or(0, |b| {
                self.m.actors[self.k.pods[b.source].actor].connections[b.call.connection].cancel_ps
            }))),
        };
        if !matches!(r.state, State::Queued | State::Running)
            || cancel_at == Some(self.k.now)
            || r.receiver_deadline == Some(self.k.now)
        {
            self.end(id, reason);
            return;
        }
        let (identity, route, start, parent) = (r.identity(), r.route, r.start, r.parent);
        let lease = r.lease;
        let dest = r.pod;
        let opened_at = r.opened_at;
        let r = self.k.jobs.live(id);
        r.timing.expired = reason == End::Timeout;
        r.detached = Some(Detached {
            since: self.k.now,
            cancel_at,
        });
        r.deadline = None;
        // Client-visible completion always ends the outstanding request.
        // Abandoning an HTTP/1.1 response closes its connection immediately.
        // A PostgreSQL session drains until the query completes or cancels.
        if let Some((source, k)) = lease {
            self.k.pods[source].pools[k].returned(dest.unwrap());
            if self.m.routes[route].protocol() == Protocol::Http1 {
                self.k.jobs.live(id).lease = None;
                self.return_lease(source, k, dest, opened_at, reason);
            }
        }
        if let Some(t) = cancel_at {
            self.timer(t, Timer::Cancel(id));
        }
        self.k.stats[route].detached += 1;
        if let Some(o) = &mut self.obs {
            o.bucket.routes[route].detached += 1;
            o.event(self.m, self.k.now, route, "detached", identity);
        }
        self.outcome(identity, route, start, parent, reason);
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
        let reason = match (reason, self.m.routes[req.route].response_class()) {
            (End::Success, Some(HttpClass::ClientError)) => End::Http4xx,
            (End::Success, Some(HttpClass::ServerError)) => End::Http5xx,
            _ => reason,
        };
        if let Some(probe) = &mut self.probe {
            let mut clock = req.timing;
            let now = req.detached.map_or(self.k.now, |d| d.since);
            clock.expired = (clock.expired || reason == End::Timeout)
                && matches!(req.state, State::Running | State::Queued)
                && clock.arrived <= now;
            probe.observe(
                req.route,
                req.start,
                now,
                &clock,
                reason == End::Success && req.detached.is_none(),
            );
        }
        self.k.reserved -= req.children.len() + req.steps.len();
        for child in &req.children {
            if let Answer::InFlight(id) = child {
                self.disconnect(*id, End::Cancelled);
            }
        }
        self.k.lifetime += (self.k.now - req.start) as u128;
        if let Some(detached) = req.detached {
            // The caller has already received a result and may have retried.
            // A PostgreSQL session is still leased until this final response.
            if let Some(o) = &mut self.obs {
                count(
                    &mut o.bucket.routes[req.route].detached_ps,
                    self.k.now - detached.since,
                );
                o.event(self.m, self.k.now, req.route, "released", req.identity());
            }
            self.k.stats[req.route].detached_ps += u128::from(self.k.now - detached.since);
            self.release(&req, reason);
            return;
        }
        self.release(&req, reason);
        self.outcome(req.identity(), req.route, req.start, req.parent, reason);
    }

    fn outcome(
        &mut self,
        identity: Identity,
        route: usize,
        start: Time,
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
                // Save the selected run's failures even when it had no
                // baseline. These observations never enter a checkpoint.
                if o.checkpoint_ps.is_some() && o.failed_roots.len() < MAX_PENDING {
                    o.failed_roots.push(identity.logical_root);
                }
            }
            if !ok || o.detailed {
                o.event(self.m, self.k.now, route, status, identity);
            }
        }
        let stats = &mut self.k.stats[route];
        stats.samples.record(ok, elapsed);
        if !ok {
            *stats.reasons.entry(reason.label().to_owned()).or_default() += 1;
        }
        self.k.windows.record(route, start, ok, elapsed);
        let name = &self.m.routes[route].name;
        if reason == End::Timeout {
            self.k.findings.fail(
                || crate::invariant::Builtin::Deadline(self.m.routes[route].id.clone()),
                format!("latency_below_timeout {name}"),
                Some(self.k.now),
                || {
                    format!(
                        "Operation #{} timed out after {}ms",
                        identity.operation,
                        milliseconds(elapsed)
                    )
                },
            );
        }
        if self.replay == Some(self.k.now) && !ok {
            self.note(|| {
                format!(
                    "#{} {name} {} after {}ms (root #{})",
                    identity.operation,
                    reason.label(),
                    milliseconds(elapsed),
                    identity.root
                )
            });
        }
        let Some(mut branch) = parent else {
            self.k.returned += 1;
            self.k.failed_requests += u64::from(!ok);
            if !ok && self.s.compare && self.k.root_failures.len() < MAX_PENDING {
                self.k.root_failures.push(identity.logical_root);
            }
            return;
        };
        if reason == End::Cancelled {
            return;
        }
        let parent = branch.parent;
        let r = self.k.jobs.live(parent);
        r.children[branch.slot] = Answer::Empty;
        if ok {
            self.answer(parent, branch.step);
        } else {
            let conn = &self.m.actors[self.k.pods[branch.source].actor].connections
                [branch.call.connection];
            if reason != End::Http4xx && branch.attempt < conn.retry.max_attempts {
                let delay = conn.retry.delay_ps(
                    branch.attempt,
                    Self::mix(Self::branch_key(r.key, branch) ^ 4),
                );
                if let Some(o) = &mut self.obs {
                    count(&mut o.bucket.routes[route].backoff, delay);
                }
                branch.attempt += 1;
                self.later(self.k.now.saturating_add(delay), Action::Launch(branch));
            } else {
                self.end(parent, End::Downstream)
            }
        }
    }
}
