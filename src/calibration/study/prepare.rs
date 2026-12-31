//! Build a deterministic set of original timing hypotheses.
use super::*;

// The compiler has removed unreachable and disabled branches. Considering
// shared resources here avoids one mixed schedule per unrelated parent.
fn assumptions(m: &Model, s: &Scenario) -> (Vec<Assumptions>, usize) {
    let mut varying = 0;
    let mut repeated = false;
    let mut measured = false;
    let mut parents = vec![];
    let mut clients = BTreeMap::<usize, BTreeSet<usize>>::new();
    let mut variable_transit = false;
    let depths = fit::depths(s);
    for (i, route) in m.routes.iter().enumerate() {
        if depths[i] == 0 {
            continue;
        }
        measured |= !fit::fixed(&route.measurement);
        varying += usize::from(route.measurement.needs_curve());
        if s.calls[i].is_empty() {
            continue;
        }
        parents.push(i);
        let mut variable_children = 0;
        for c in &s.calls[i] {
            variable_transit |= !m.actors[route.actor].connections[c.connection]
                .network_ps
                .is_fixed();
            if m.routes[c.target].measurement.needs_curve() {
                variable_children += c.count;
            }
            clients
                .entry(m.routes[c.target].actor)
                .or_default()
                .insert(i);
        }
        repeated |= variable_children > 1;
    }
    let curves = &[Curve::Exponential, Curve::Linear][..if varying > 0 { 2 } else { 1 }];
    let correlations = &[
        Correlation::Independent,
        Correlation::Aligned,
        Correlation::Staggered,
    ][..if varying > 1 || repeated { 3 } else { 1 }];
    let leads = &[0, 50, 100][..if parents.is_empty() { 1 } else { 3 }];
    let patterns: Vec<_> = if measured || variable_transit {
        Pattern::ALL.into_iter().map(Some).collect()
    } else {
        vec![None]
    };
    let mut result = vec![];
    for &curve in curves {
        for &correlation in correlations {
            for &dispatch_percent in leads {
                for &pattern in &patterns {
                    result.push(Assumptions {
                        source: s.name.clone(),
                        pattern,
                        curve,
                        correlation,
                        dispatch_percent,
                        sequential_route: None,
                    });
                }
            }
        }
    }
    let shared = clients
        .values()
        .filter(|v| v.len() > 1)
        .flatten()
        .copied()
        .collect::<BTreeSet<_>>();
    let templates = result
        .iter()
        .filter(|h| h.dispatch_percent == 0)
        .cloned()
        .collect::<Vec<_>>();
    let count = result.len() + shared.len() * templates.len();
    for i in shared {
        for template in &templates {
            if result.len() >= MODEL_LIMIT {
                break;
            }
            result.push(Assumptions {
                sequential_route: Some(m.routes[i].id.clone()),
                ..template.clone()
            });
        }
    }
    (result, count)
}
pub(super) fn fingerprint(fit: &Fit, m: &Model, pairing: bool) -> Result<String, String> {
    let mut digest = Sha256::new();
    digest.update(
        serde_json::to_vec(&(
            fit.curve,
            fit.correlation,
            fit.dispatch_percent,
            fit.sequential_route.map(|i| &m.routes[i].id),
        ))
        .map_err(|e| e.to_string())?,
    );
    for (route, rule) in m.routes.iter().zip(&fit.rules) {
        if let Some(r) = rule {
            // Directly supplied fixed responses are explicit deployment inputs.
            // Inferred admission and join costs must still match across recordings.
            let bytes = if pairing && fit::fixed(&route.measurement) {
                serde_json::to_vec(&(&route.id, r.floor_ps, &r.bins))
            } else {
                serde_json::to_vec(&(&route.id, &route.measurement, r))
            };
            digest.update(bytes.map_err(|e| e.to_string())?);
        }
    }
    Ok(format!("{:x}", digest.finalize()))
}

fn initial(m: &Model, s: &Scenario, h: &Assumptions) -> Result<Fit, String> {
    let mut rules = Vec::with_capacity(m.routes.len());
    for (i, (route, depth)) in m.routes.iter().zip(fit::depths(s)).enumerate() {
        rules.push(if depth == 0 {
            None
        } else {
            let upper_ps = fit::upper(&route.measurement, h.curve);
            Some(Rule {
                newly_variable: false,
                shifts: if h.correlation == Correlation::Staggered {
                    phases(
                        &s.calls[i],
                        |j| m.routes[j].measurement.needs_curve(),
                        |_| false,
                    )
                } else {
                    vec![]
                },
                curve: h.curve,
                upper_ps,
                floor_ps: 0,
                profile: Some(route.measurement.compile(upper_ps, h.curve)?),
                pending: false,
                bins: vec![],
            })
        });
    }
    Ok(Fit {
        curve: h.curve,
        correlation: h.correlation,
        dispatch_percent: h.dispatch_percent,
        sequential_route: h
            .sequential_route
            .as_ref()
            .and_then(|id| m.routes.iter().position(|r| r.id == *id)),
        rules,
    })
}

pub(super) fn exhaustion(message: &str) -> bool {
    message.contains("budget exhausted") || message.contains("scan budget exceeded")
}

impl Study {
    /// Explain static eligibility for the first fixed schedule. Runtime
    /// contention can still trigger the reference path.
    pub fn preflight(m: &Model, s: &Scenario) -> Result<Scenario, String> {
        let (params, _) = assumptions(m, s);
        let h = &params[0];
        if h.pattern.is_some() {
            return Err("Eligibility depends on fitted response curves".into());
        }
        let mut planned = s.clone();
        planned.timing = Some(fit::isolated(m, s, initial(m, s, h)?)?.fit);
        Ok(planned)
    }
    pub fn new(original: Model, rules: Rules, compared: bool) -> Self {
        Self {
            original,
            rules,
            compared,
            prepared: BTreeMap::new(),
        }
    }
}

impl Prepared {
    pub(super) fn prepare(
        m: &Model,
        scope: &Scenario,
        rules: &Rules,
        work: &mut Work,
        tick: &impl Fn(u64) -> Result<(), String>,
    ) -> Result<Self, String> {
        let limit = work.hypotheses + MODEL_LIMIT;
        let all = Self::fit(m, scope, rules, work, limit, tick)?;
        if !all.models.is_empty() || all.untested != 0 || scope.workload.len() < 2 {
            return Ok(all);
        }
        // A missing fit can invalidate every root sharing a queue or
        // connection. Try each independent component before giving up
        // on the whole scenario. Never synthesize a fit for excluded work.
        let mut remaining = scope.clone();
        let mut supported = scope.clone();
        let mut omitted = BTreeSet::new();
        let mut rejected = vec![];
        while let Some(w) = remaining.workload.last() {
            let ids =
                evidence::connected(m, scope, &BTreeSet::from([m.routes[w.entry].id.clone()]));
            let mut part = remaining.clone();
            let belongs = |w: &crate::input::Stream| ids.contains(&m.routes[w.entry].id);
            part.workload.retain(belongs);
            if part.workload.len() == scope.workload.len() {
                return Ok(all);
            }
            remaining.workload.retain(|w| !belongs(w));
            let tested = Self::fit(m, &part, rules, work, limit, tick)?;
            if tested.untested > 0 {
                return Ok(Self {
                    untested: tested.untested,
                    ..all
                });
            }
            if tested.models.is_empty() {
                supported.workload.retain(|w| !belongs(w));
                omitted.extend(ids);
                rejected.extend(tested.rejected.into_iter().map(|mut failure| {
                    failure.omitted_component = true;
                    failure
                }));
            }
        }
        if omitted.is_empty() || supported.workload.is_empty() {
            return Ok(all);
        }
        let mut result = Self::fit(m, &supported, rules, work, limit, tick)?;
        result.rejected.extend(rejected);
        result.omitted = omitted;
        Ok(result)
    }
    fn fit(
        m: &Model,
        scope: &Scenario,
        rules: &Rules,
        work: &mut Work,
        limit: usize,
        tick: &impl Fn(u64) -> Result<(), String>,
    ) -> Result<Self, String> {
        let (pending, total) = assumptions(m, scope);
        let mut rejected = vec![];
        let mut known = BTreeMap::<String, usize>::new();
        let mut models = Vec::<Timing>::new();
        let mut retained = 0;
        let mut tested = 0;
        for h in pending {
            tick(0)?;
            if work.hypotheses >= limit
                || (work.calibration_passes >= Work::FIT_PASSES && h.pattern.is_some())
                || !work.permits(1, 1)
            {
                break;
            }
            let mut s = scope.clone();
            let fit = initial(m, &s, &h)?;
            let result = if let Some(pattern) = h.pattern {
                s.pattern = pattern;
                s.seed = 100;
                match fit::calibrate(m, &s, rules, fit, work, tick) {
                    Err(e) if exhaustion(&e) => break,
                    other => other?,
                }
            } else {
                fit::isolated(m, &s, fit).map_err(fit::Issue::incompatible)
            };
            work.hypotheses += 1;
            match result {
                Err(issue) => rejected.push(Rejection {
                    assumptions: h,
                    reason: issue.reason,
                    unresolved: issue.unresolved,
                    omitted_component: false,
                }),
                Ok(c) => {
                    let fit_id = fingerprint(&c.fit, m, false)?;
                    let incomplete = m
                        .routes
                        .iter()
                        .filter(|r| c.checks.get(&r.name).is_some_and(Check::incomplete))
                        .map(|r| r.id.clone())
                        .collect::<BTreeSet<_>>();
                    if let Some(&j) = known.get(&fit_id) {
                        // A second load can expose censored responses even
                        // when it yields exactly the same dispatch schedule.
                        let v = &mut models[j].verified;
                        v.additional_sources.push(h);
                        v.incomplete_routes.extend(incomplete);
                    } else {
                        known.insert(fit_id.clone(), models.len());
                        retained += c
                            .fit
                            .rules
                            .iter()
                            .flatten()
                            .map(|rule| 1 + rule.bins.len())
                            .sum::<usize>();
                        if retained > 2_000_000 {
                            break;
                        }
                        let pairing_id = fingerprint(&c.fit, m, true)?;
                        models.push(Timing {
                            fit: c.fit,
                            verified: Verified {
                                assumptions: h,
                                proposed_curve: None,
                                proposed_correlation: None,
                                additional_sources: vec![],
                                incomplete_routes: incomplete,
                                passes: c.passes,
                                checks: c.checks,
                                fit_id,
                                pairing_id,
                            },
                        });
                    }
                }
            }
            tested += 1;
        }
        Ok(Self {
            omitted: BTreeSet::new(),
            models,
            rejected,
            untested: total - tested,
        })
    }
}
