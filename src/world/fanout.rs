//! A single inbound request starts every leaf immediately. Specialize only
//! while all grants are uncontested. If one condition fails, discard this
//! private summary and execute the reference engine from time zero.
use super::*;
use report::RouteReport;

pub(crate) struct Plan<'a> {
    m: &'a Model,
    s: &'a Scenario,
    rules: &'a Rules,
    fit: &'a crate::calibration::Fit,
    root: usize,
    limit: usize,
    ttl: u64,
    uniform: Option<u64>,
}
pub(crate) fn compile<'a>(
    m: &'a Model,
    s: &'a Scenario,
    rules: &'a Rules,
) -> Result<Plan<'a>, &'static str> {
    let [stream] = s.workload.as_slice() else {
        return Err("requires one input stream");
    };
    let root = stream.entry;
    let calls = &s.calls[root];
    let fit = s.timing.as_ref().ok_or("requires frozen timing")?;
    if rules.has_objectives()
        || !s.events.is_empty()
        || calls.is_empty()
        || !s.gates[root].is_empty()
        || calls.len() + 1 != m.routes.len()
        || m.routes.len() != m.actors.len()
        || m.actors[m.routes[root].actor].connections.len() != calls.len()
    {
        return Err("requires one independent star without events or window objectives");
    }
    let mut limit = usize::MAX;
    let mut ttl = stream.timeout_ps.unwrap_or(u64::MAX);
    let mut actors = BTreeSet::new();
    let mut uniform = fit
        .fixed_ps(root)
        .filter(|(t, delay)| *t > 0 && *delay == 0)
        .map(|p| p.0);
    for route in &m.routes {
        let actor = &m.actors[route.actor];
        if !actors.insert(route.actor)
            || actor.replicas != 1
            || actor.is_database()
            || actor.queue.capacity != 0
            || route.response_class() != Some(HttpClass::Ok)
        {
            return Err("requires single-replica HTTP success routes with no queues");
        }
        limit = limit.min(actor.workers);
    }
    let mut seen = BTreeSet::new();
    for c in calls {
        let edge = &m.actors[m.routes[root].actor].connections[c.connection];
        let pool = &edge.pool;
        if !seen.insert(c.target)
            || c.target == root
            || !s.calls[c.target].is_empty()
            || !m.actors[m.routes[c.target].actor].connections.is_empty()
            || c.count != 1
            || c.probability_ppm != 1_000_000
            || edge.network_ps.max() != 0
            || edge.retry.max_attempts != 1
            || pool.queue.capacity != 0
            || pool.min_size > 0
            || pool.idle_timeout_ps.is_some()
            || pool.max_lifetime_ps.is_some()
        {
            return Err("requires unconditional independent calls with unmanaged pools");
        }
        limit = limit.min(pool.size);
        ttl = ttl.min(edge.timeout_ps);
        uniform = uniform.filter(|t| fit.fixed_ps(c.target) == Some((*t, 0)));
    }
    limit = limit.min(MAX_PENDING / (8 * m.routes.len()));
    if limit < 2 {
        return Err("insufficient guaranteed headroom");
    }
    Ok(Plan {
        m,
        s,
        rules,
        fit,
        root,
        limit,
        ttl,
        uniform,
    })
}
impl Plan<'_> {
    pub(crate) fn run(
        self,
        mut tick: impl FnMut(u64) -> Result<(), String>,
    ) -> Result<Report, String> {
        let Self {
            m,
            s,
            rules,
            root,
            fit,
            limit,
            ttl,
            uniform,
        } = self;
        let mut arrivals = Arrivals::new(m, s);
        let mut stats: Vec<_> = m.routes.iter().map(|_| Samples::default()).collect();
        let mut due = BTreeMap::<u64, u64>::new();
        let mut roots = VecDeque::new();
        let mut peak = 0;
        let mut lifetime = 0u128;
        let mut live = 0;
        let mut n = 0;
        let mut last = s.duration_ps - 1;
        let weight = m.routes.len() as u64;
        // The fallback discards simulated results, but the study must still
        // account for traffic windows and summary work already visited.
        macro_rules! fallback {
            () => {{
                let mut r = super::execute(m, s, rules, None, None, None, |k, _| tick(k.now))?;
                r.scans += n * weight + arrivals.scans();
                if r.scans > MAX_SCANS {
                    return Err(budget("resource visits", r.scans, MAX_SCANS, r.tick_ps));
                }
                return Ok(r);
            }};
        }
        let mut next_check = 0;
        while let Some(t) = arrivals.peek() {
            let visits = n + arrivals.scans();
            if visits >= next_check {
                tick(t)?;
                next_check = visits + 1024
            }
            let Some((_, ordinal)) = arrivals.pop(s)? else {
                continue;
            };
            while roots.front().is_some_and(|x| *x <= t) {
                roots.pop_front();
            }
            while due.first_key_value().is_some_and(|(x, _)| *x <= t) {
                live -= due.pop_first().unwrap().1;
            }
            // One root per release for fixed stars. For a varying star the
            // latest leaf can differ per root, so count only live roots.
            if roots.len() + 1 >= limit {
                fallback!()
            }
            n += 1;
            if n * weight >= MAX_STARTS {
                return Err(budget("starts", n * weight, MAX_STARTS - 1, t));
            }
            let hold = if let Some(h) = uniform {
                if h >= ttl {
                    fallback!()
                }
                lifetime += u128::from(h) * u128::from(weight);
                *due.entry(t + h).or_default() += weight;
                h
            } else {
                let key = root_key(s.seed, s.workload[0].key, ordinal);
                let u = World::mix(key ^ 1);
                let Some((mut h, 0)) = fit.schedule(root, u, None) else {
                    fallback!()
                };
                for (step, c) in s.calls[root].iter().enumerate() {
                    let child = World::mix(key ^ branch_salt(c.key, 0, 1));
                    let draw = fit.child_draw((root, u), step, 0, World::mix(child ^ 1), 1);
                    let Some((v, _)) =
                        fit.schedule(c.target, draw, fit.inherited_rank(c.target, 1, u))
                    else {
                        fallback!()
                    };
                    if v == 0 || v >= ttl {
                        fallback!()
                    }
                    *due.entry(t + v).or_default() += 1;
                    stats[c.target].record(true, v);
                    lifetime += u128::from(v);
                    h = h.max(v);
                }
                if h >= ttl {
                    fallback!()
                }
                stats[root].record(true, h);
                *due.entry(t + h).or_default() += 1;
                lifetime += u128::from(h);
                h
            };
            // A monotone upper envelope also bounds overlapping variable
            // durations when release order differs from arrival order.
            roots.push_back((t + hold).max(roots.back().copied().unwrap_or(0)));
            last = last.max(t + hold);
            live += weight;
            peak = peak.max(live);
        }
        tick(last)?;
        let mut findings = invariant::static_checks(m, s)?;
        if n == 0 {
            findings.gap(
                invariant::Gap::NoRequests,
                "Workload generated no requests".into(),
            );
        }
        // An eligible star always starts every leaf for every arrival.
        let coverage = report::TimerCoverage::new(s, n > 0);
        let routes = m
            .routes
            .iter()
            .zip(coverage.missing(m, s))
            .enumerate()
            .map(|(i, (r, unobserved_timers))| {
                (
                    r.name.clone(),
                    RouteReport {
                        attempts: n,
                        unobserved_timers,
                        timed_attempts: if i != root || s.workload[0].timeout_ps.is_some() {
                            n
                        } else {
                            0
                        },
                        completed: n,
                        failures: 0,
                        p99_ps: if n == 0 {
                            None
                        } else {
                            uniform.or_else(|| stats[i].percentile(99))
                        },
                        reasons: BTreeMap::new(),
                        detached: 0,
                        detached_ps: 0,
                    },
                )
            })
            .collect();
        // Per operation reserve 2 replica visits, 2 pool visits, 2 routing
        // visits, 1 work timer, and 2 visits for expiry or reclamation.
        // See docs/architecture/execution.md for the headroom argument.
        let replay_scans = 9 * n * weight + arrivals.scans();
        Ok(Report {
            calibration: None,
            root_failures: vec![],
            scans: n * weight + arrivals.scans(),
            replay_scans,
            scenario: s.name.clone(),
            seed: s.seed,
            tick_ps: last,
            requests: n,
            failed_requests: 0,
            operations: n * weight,
            peak_live_operations: peak,
            operation_ps: lifetime,
            occupancy_ps: lifetime,
            routes,
            peak_connections: BTreeMap::new(),
            findings,
            snapshot: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{calibration::Study, traffic::Pattern};
    mod fixture {
        include!("../../tests/support/star.rs");
    }
    #[test]
    fn exact_reports_for_uncontested_stars_and_saturation_fallback() {
        for n in [1, 3, 7] {
            for cap in [2, 1000, 8000] {
                let (mut actors, traffic) = fixture::star(n, cap, 3);
                actors["actors"][0]["connections"][0]["balance"] =
                    serde_json::json!("least_outstanding_requests");
                let m = parse(&actors.to_string(), &traffic.to_string()).unwrap();
                let rules = Rules::parse(&m, "invariants: []").unwrap();
                let mut s = Study::preflight(&m, &m.scenarios[0]).unwrap();
                for pattern in Pattern::ALL {
                    s.pattern = pattern;
                    let compiled = compile(&m, &s, &rules).unwrap();
                    assert_eq!(compiled.uniform, Some(MS));
                    let full = execute(&m, &s, &rules, None, None, None, |_, _| Ok(())).unwrap();
                    let fast = compiled.run(|_| Ok(())).unwrap();
                    assert_eq!(
                        serde_json::to_value(&fast).unwrap(),
                        serde_json::to_value(&full).unwrap(),
                        "{pattern:?} fanout {n}, limit {cap}"
                    );
                    assert!(
                        fast.replay_scans >= full.scans,
                        "summary must reserve a complete general replay"
                    );
                    if cap == 8000 {
                        assert_eq!(fast.scans, full.operations + 1);
                        assert_eq!(full.operations, full.requests * (n as u64 + 1));
                        assert_eq!(full.operation_ps, full.operations as u128 * MS as u128);
                        assert_eq!(full.failed_requests, 0);
                    }
                }
            }
        }
    }

    #[test]
    fn fanout_checks_cancellation_and_charges_windows_between_arrivals() {
        let (actors, mut traffic) = fixture::star(1, 8000, 1);
        traffic["scenarios"][0]["workload"][0]["rps"] = serde_json::json!({
            "window":"100ns","points":[{"percentile":"p50","value":0},{"percentile":"p100","value":1}]
        });
        let m = parse(&actors.to_string(), &traffic.to_string()).unwrap();
        let rules = Rules::parse(&m, "invariants: []").unwrap();
        let s = Study::preflight(&m, &m.scenarios[0]).unwrap();
        let stopped = compile(&m, &s, &rules).unwrap().run(|t| {
            if t > 0 && t < MS {
                Err("stopped".into())
            } else {
                Ok(())
            }
        });
        assert_eq!(stopped.err().as_deref(), Some("stopped"));
        let fast = compile(&m, &s, &rules).unwrap().run(|_| Ok(())).unwrap();
        let full = execute(&m, &s, &rules, None, None, None, |_, _| Ok(())).unwrap();
        assert_eq!((fast.operations, fast.scans), (2, 10_002));
        assert!(fast.replay_scans >= full.scans);
    }

    #[test]
    fn study_selects_only_summaries_with_room_for_replay() {
        let (actors, traffic) = fixture::star(1, 8000, 1);
        let m = parse(&actors.to_string(), &traffic.to_string()).unwrap();
        let rules = || Rules::parse(&m, "invariants: []").unwrap();
        for (room, selectable) in [(20_001, false), (20_002, true)] {
            let mut work = crate::calibration::Work::default();
            let mut study = Study::new(m.clone(), rules(), false);
            work.scans = MAX_SCANS - room;
            let selected = study
                .select(&m, &m.scenarios[0], &rules(), None, &mut work, |_| Ok(()))
                .unwrap();
            // The first steady trial generates 2,000 operations and one
            // rate sample. A general replay needs a separate reservation.
            assert_eq!(selected.scenario.is_some(), selectable);
            assert_eq!(work.reserved_scans, if selectable { 18_001 } else { 0 });
        }
    }
}
