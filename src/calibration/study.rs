//! Execute matched runs in a stable order and retain one replayable witness.
mod evidence;
mod prepare;
use super::*;
use crate::{paired, traffic::Pattern};
pub(crate) use evidence::Evidence;
use evidence::{affected, detail, thresholds, unsupported};
use fit::Check;
use prepare::exhaustion;
use sha2::{Digest, Sha256};

const REPETITIONS: usize = 8;
pub(super) const MODEL_LIMIT: usize = 64;

#[derive(Clone, Debug, Deserialize, Serialize)]
struct Assumptions {
    source: String,
    pattern: Option<Pattern>,
    curve: Curve,
    correlation: Correlation,
    dispatch_percent: u64,
    sequential_route: Option<String>,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
struct Rejection {
    assumptions: Assumptions,
    reason: String,
    unresolved: bool,
    omitted_component: bool,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
struct Verified {
    assumptions: Assumptions,
    proposed_curve: Option<Curve>,
    proposed_correlation: Option<Correlation>,
    additional_sources: Vec<Assumptions>,
    incomplete_routes: BTreeSet<String>,
    passes: usize,
    checks: BTreeMap<String, Check>,
    fit_id: String,
    pairing_id: String,
}
struct Timing {
    fit: Fit,
    verified: Verified,
}
pub(crate) struct Study {
    original: Model,
    rules: Rules,
    compared: bool,
    prepared: BTreeMap<String, Prepared>,
}
struct Prepared {
    models: Vec<Timing>,
    rejected: Vec<Rejection>,
    untested: usize,
    omitted: BTreeSet<String>,
}
pub(crate) struct Selection {
    pub scenario: Option<Scenario>,
    pub report: Report,
    digest: Option<Vec<u8>>,
}

#[derive(Clone, Copy)]
struct Case {
    model: usize,
    pattern: Pattern,
    repetition: usize,
    gap: Option<u64>,
}
impl Case {
    fn apply(self, s: &Scenario, fit: &Fit, compare: bool) -> Scenario {
        let mut s = s.clone();
        s.pattern = self.pattern;
        s.seed = self.repetition as u64;
        s.burst_gap_ps = self.gap;
        s.timing = Some(fit.clone());
        s.compare = compare;
        s
    }
}

fn targeted(m: &Model, s: &Scenario) -> BTreeSet<u64> {
    let mut gaps = BTreeSet::new();
    for (i, calls) in s.calls.iter().enumerate() {
        for c in calls {
            let edge = &m.actors[m.routes[i].actor].connections[c.connection];
            for retry in 1..edge.retry.max_attempts {
                for draw in [0, u64::MAX] {
                    let t = edge
                        .timeout_ps
                        .saturating_add(edge.retry.delay_ps(retry, draw));
                    if t < s.duration_ps {
                        gaps.insert(t);
                    }
                }
            }
        }
    }
    gaps
}

fn cases(n: usize, gaps: &BTreeSet<u64>) -> Vec<Case> {
    let mut result = vec![];
    for repetition in 0..REPETITIONS {
        for pattern in Pattern::ALL {
            for model in 0..n {
                result.push(Case {
                    model,
                    pattern,
                    repetition,
                    gap: None,
                })
            }
        }
    }
    for (i, &gap) in gaps.iter().take(8).enumerate() {
        for model in 0..n {
            result.push(Case {
                model,
                pattern: Pattern::Bursty,
                repetition: REPETITIONS + i,
                gap: Some(gap),
            })
        }
    }
    result
}

fn execute(
    m: &Model,
    s: &Scenario,
    rules: &Rules,
    tick: &(impl Fn(u64) -> Result<(), String> + Sync),
) -> Result<Report, String> {
    match world::fanout::compile(m, s, rules) {
        Ok(plan) => plan.run(tick),
        Err(_) => world::execute(m, s, rules, None, None, None, |k, _| tick(k.now)),
    }
}

struct Completed {
    after: Report,
    before: Option<Report>,
    case: Case,
}

impl Selection {
    pub fn verify(&self, replayed: &Report) -> Result<(), String> {
        let digest = Sha256::digest(serde_json::to_vec(replayed).map_err(|e| e.to_string())?);
        if self
            .digest
            .as_ref()
            .is_some_and(|expected| digest.as_slice() == expected)
        {
            Ok(())
        } else {
            Err("recording execution diverged from the selected run".into())
        }
    }
}
impl Study {
    pub fn select(
        &mut self,
        m: &Model,
        s: &Scenario,
        rules: &Rules,
        requested: Option<&str>,
        work: &mut Work,
        tick: impl Fn(u64) -> Result<(), String> + Sync,
    ) -> Result<Selection, String> {
        let original = &self.original;
        let old = original
            .scenarios
            .iter()
            .find(|r| r.name == s.name)
            .ok_or("missing matched scenario")?;
        if !paired::aligned(original, old, m, s) {
            return Err("comparison requires identical offered traffic".into());
        }
        let prepared = match self.prepared.entry(s.name.clone()) {
            std::collections::btree_map::Entry::Occupied(e) => e.into_mut(),
            std::collections::btree_map::Entry::Vacant(e) => {
                e.insert(Prepared::prepare(original, old, &self.rules, work, &tick)?)
            }
        };
        let mut evidence = Evidence {
            timeout_bounds: thresholds(m, s),
            untested_models: prepared.untested,
            rejected: prepared.rejected.clone(),
            omitted_routes: prepared.omitted.clone(),
            ..Default::default()
        };
        let mut models = vec![];
        // Exclude traffic only when the component remains independent in
        // the proposal. A new warm pool can introduce a shared resource.
        let omitted = &evidence.omitted_routes;
        let independent = evidence::connected(m, s, omitted).is_subset(omitted);
        let covers = |fit: &Fit, model: &Model, depths: &[usize]| {
            independent
                && depths
                    .iter()
                    .zip(&fit.rules)
                    .zip(&model.routes)
                    .all(|((&d, rule), r)| d == 0 || rule.is_some() || omitted.contains(&r.id))
        };
        let before_depths = fit::depths(old);
        let after_depths = fit::depths(s);
        let edited = evidence::edits(original, m, &after_depths, omitted);
        let proposed_ranks = edited.iter().map(|&(i, _, _)| i).collect::<BTreeSet<_>>();
        let has_choice = proposed_ranks.iter().any(|&i| {
            let points = m.routes[i].measurement.anchors();
            points[0].0 > 0
                || points.last().unwrap().0 < RANKS
                || points
                    .windows(2)
                    .any(|p| p[0].1 != p[1].1 && p[1].0 - p[0].0 > 1)
        });
        let curves = &[Curve::Exponential, Curve::Linear][..if has_choice { 2 } else { 1 }];
        let dependences = if s.calls.iter().enumerate().any(|(i, calls)| {
            usize::from(proposed_ranks.contains(&i))
                + calls
                    .iter()
                    .filter(|c| proposed_ranks.contains(&c.target))
                    .map(|c| c.count)
                    .sum::<usize>()
                > 1
        }) {
            &[
                Correlation::Independent,
                Correlation::Aligned,
                Correlation::Staggered,
            ][..]
        } else {
            &[Correlation::Independent][..]
        };
        for timing in &prepared.models {
            let b = &timing.fit;
            if !covers(b, original, &before_depths) {
                continue;
            }
            // If each parent must release its calls immediately to attain
            // the measured response, these hypotheses have one dispatch
            // schedule. A changed deployment or fault may break the bound.
            if !self.compared
                && s.events.iter().all(|e| {
                    !s.calls
                        .iter()
                        .enumerate()
                        .any(|(i, c)| !c.is_empty() && m.routes[i].actor == e.actor)
                })
                && timing.verified.passes == 0
                && (b.dispatch_percent > 0 || b.sequential_route.is_some())
                && s.calls.iter().enumerate().all(|(i, c)| {
                    c.is_empty()
                        || b.rules[i]
                            .as_ref()
                            .is_some_and(|r| r.upper_ps == r.floor_ps)
                })
            {
                continue;
            }
            // Only change dependence when every original duration is fixed.
            // Otherwise a different coupling can move an unchanged draw.
            let correlations = if timing.verified.passes == 0 {
                dependences
            } else {
                std::slice::from_ref(&b.correlation)
            };
            for (&curve, &correlation) in curves
                .iter()
                .flat_map(|c| correlations.iter().map(move |d| (c, d)))
            {
                if models.len() >= MODEL_LIMIT {
                    evidence.untested_models += 1;
                    continue;
                }
                let a = match b.rebind(original, m, s, curve, correlation) {
                    Ok(fit) if covers(&fit, m, &after_depths) => fit,
                    other => {
                        evidence.rejected.push(Rejection {
                            assumptions: timing.verified.assumptions.clone(),
                            unresolved: true,
                            omitted_component: false,
                            reason: other.err().unwrap_or_else(|| {
                                "Proposed calls have no original response model".into()
                            }),
                        });
                        continue;
                    }
                };
                let mut verified = timing.verified.clone();
                if !edited.is_empty() {
                    verified.proposed_curve = Some(curve);
                    if correlations.len() > 1 {
                        verified.proposed_correlation = Some(correlation);
                    }
                    let mut id = Sha256::new();
                    id.update(&verified.fit_id);
                    id.update(prepare::fingerprint(&a, m, false)?);
                    verified.fit_id = format!("{:x}", id.finalize());
                }
                evidence.models.push(verified);
                models.push((b, a));
            }
        }
        let mut gaps = targeted(original, old);
        gaps.extend(targeted(m, s));
        let plan = cases(models.len(), &gaps);
        evidence.skipped_runs = gaps.len().saturating_sub(8) * models.len() + plan.len();
        let mut paired = paired::Analysis::default();
        let mut selected: Option<(u8, Case, Report)> = None;
        let run = |&case: &Case| -> Result<Completed, String> {
            let (base, change) = &models[case.model];
            let after = execute(m, &case.apply(s, change, self.compared), rules, &tick)?;
            let before = if self.compared {
                Some(execute(
                    original,
                    &case.apply(old, base, true),
                    &self.rules,
                    &tick,
                )?)
            } else {
                None
            };
            Ok(Completed {
                case,
                after,
                before,
            })
        };
        // At most two independent cases are live. Reduce strictly in plan
        // order. CPU availability and completion order cannot select a witness.
        let mut batch = 1;
        let mut count = 0;
        // Hold one full rerun in reserve regardless of observation settings
        // or explicit witness selection. Reserve the largest completed case.
        let prior = (work.reserved_starts, work.reserved_scans);
        let mut retained = 0;
        let mut cost = (1, 1);
        'study: while count < plan.len() && work.permits(cost.0, cost.1) && retained < 200_000 {
            let chunk = &plan[count..(count + batch).min(plan.len())];
            let results = if chunk.len() == 1 {
                vec![run(&chunk[0])]
            } else {
                std::thread::scope(|scope| {
                    let second = scope.spawn(|| run(&chunk[1]));
                    let first = run(&chunk[0]);
                    vec![first, second.join().expect("comparison worker panicked")]
                })
            };
            for row in results {
                if !work.permits(cost.0, cost.1) || retained >= 200_000 {
                    break 'study;
                }
                let Completed {
                    mut after,
                    mut before,
                    case,
                } = match row {
                    Err(e) if exhaustion(&e) => break 'study,
                    other => other?,
                };
                cost = (after.operations, after.scans);
                work.account(&after);
                if let Some(b) = &before {
                    cost.0 += b.operations;
                    cost.1 += b.scans;
                    work.account(b);
                }
                // A summary may be affordable even when a recorded general
                // execution is not. Charge the finished trial either way.
                let mut next = *work;
                next.reserved_starts = next.reserved_starts.max(prior.0 + after.operations);
                next.reserved_scans = next.reserved_scans.max(prior.1 + after.replay_scans);
                if !next.permits(0, 0) {
                    break 'study;
                }
                *work = next;
                // Avoid threads on tiny cases and overlapping very large heaps.
                batch = if (10_000..=5_000_000).contains(&after.operations)
                    && work.permits(2 * cost.0, 2 * cost.1)
                    && after.peak_live_operations < 100_000
                    && std::thread::available_parallelism().is_ok_and(|n| n.get() > 1)
                {
                    2
                } else {
                    1
                };
                let model = &evidence.models[case.model];
                let (sparse, failures) = evidence::unsupported_ranks(m, &after, &edited);
                let mut incomplete = model.incomplete_routes.clone();
                incomplete.extend(sparse);
                after
                    .findings
                    .gaps
                    .extend(affected(m, s, &incomplete, omitted));
                if let Some(b) = before.as_mut() {
                    b.findings.gaps.extend(affected(
                        original,
                        old,
                        &model.incomplete_routes,
                        omitted,
                    ));
                }
                let after_run = (m, s, &after);
                let before_run = before.as_ref().map_or(after_run, |r| (original, old, r));
                let checks = invariant::compare(before_run, after_run, true);
                let mut detail = detail(&after, before.as_ref(), checks, case, &model.fit_id);
                detail.insufficient.extend(failures);
                if !model.incomplete_routes.is_empty() {
                    detail
                        .insufficient
                        .push("Some responses failed or were censored during calibration".into());
                }
                let witnessed = before
                    .as_ref()
                    .is_some_and(|b| paired.observe(b, &after, &detail.id, detail.targeted));
                let priority = if requested.is_some() {
                    u8::from(requested == Some(&detail.id))
                } else if witnessed {
                    4
                } else if !detail.introduced.is_empty() {
                    3
                } else if detail.new_failures.is_some_and(|n| n > 0)
                    || (!self.compared
                        && case.pattern == Pattern::Steady
                        && case.repetition == 0
                        && !detail.violations.is_empty())
                {
                    2
                } else {
                    1
                };
                if priority > 0 && selected.as_ref().is_none_or(|(p, _, _)| priority > *p) {
                    selected = Some((priority, case, after));
                    evidence.selected_run = Some(count);
                }
                retained +=
                    detail.checks.len() + detail.violations.len() + detail.insufficient.len() + 1;
                evidence.runs.push(detail);
                evidence.skipped_runs -= 1;
                count += 1;
            }
        }
        evidence.work = *work;
        let Some((_, case, mut report)) = selected else {
            if requested.is_some() {
                return Err("unknown or unexecuted run_id".into());
            }
            return unsupported(m, s, rules, evidence);
        };
        // The raw engine output precedes study-wide qualification.
        let qualified = report.findings.gaps.clone();
        report.findings.gaps.retain(|gap| {
            !matches!(
                gap,
                invariant::Gap::CensoredRoute { .. } | invariant::Gap::UnfitRoute { .. }
            )
        });
        let digest =
            Some(Sha256::digest(serde_json::to_vec(&report).map_err(|e| e.to_string())?).to_vec());
        report.findings.gaps = qualified;
        let (base, change) = &models[case.model];
        let scenario = case.apply(s, change, self.compared);
        if self.compared {
            let row = &evidence.runs[evidence.selected_run.unwrap()];
            paired.selected = row.id.clone();
            paired.comparison = row.checks.clone();
            paired.finish(
                (original, &case.apply(old, base, true)),
                (m, &scenario),
                report.requests,
                evidence.skipped_runs + evidence.untested_models > 0
                    || evidence
                        .rejected
                        .iter()
                        .any(|r| r.unresolved && !r.omitted_component),
            )?;
            report.findings.paired = Some(Box::new(paired));
        }
        evidence.finish(&mut report);
        report.calibration = Some(evidence);
        Ok(Selection {
            scenario: Some(scenario),
            report,
            digest,
        })
    }
}
