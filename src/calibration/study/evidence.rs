//! Keep the concrete run, conclusions and unresolved questions separate.
use super::*;

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(super) struct Witness {
    first_ps: Option<u64>,
    occurrences: u64,
    evidence: String,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
pub(super) struct Run {
    pub(super) id: String,
    pub(super) model: usize,
    pub(super) pattern: Pattern,
    pub(super) repetition: usize,
    pub(super) targeted: bool,
    pub(super) burst_gap_ps: Option<u64>,
    pub(super) requests: u64,
    pub(super) failed_requests: u64,
    pub(super) baseline_failed_requests: Option<u64>,
    pub(super) new_failures: Option<u64>,
    pub(super) recoveries: Option<u64>,
    pub(super) net_failures: Option<i64>,
    pub(super) first_new_failure: Option<String>,
    pub(super) first_recovery: Option<String>,
    pub(super) violations: BTreeMap<String, Witness>,
    pub(super) checks: Vec<invariant::Comparison>,
    pub(super) introduced: Vec<String>,
    pub(super) resolved: Vec<String>,
    pub(super) insufficient: Vec<String>,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
pub(super) struct Threshold {
    route: String,
    timeout_ps: u64,
    response_at_or_after_ppm: (u64, u64),
}
// A new sparse curve is a proposed input. Explore both interpolations
// without re-estimating any wait or join on the proposed deployment.
pub(super) fn edits(
    original: &Model,
    m: &Model,
    depths: &[usize],
    omitted: &BTreeSet<String>,
) -> Vec<(usize, u64, u64)> {
    let before = original
        .routes
        .iter()
        .map(|r| (&r.id, &r.measurement))
        .collect::<BTreeMap<_, _>>();
    m.routes
        .iter()
        .enumerate()
        .filter_map(|(i, r)| {
            if depths[i] == 0
                || omitted.contains(&r.id)
                || !r.measurement.needs_curve()
                || before.get(&r.id) == Some(&&r.measurement)
            {
                return None;
            }
            let (rank, need) = r
                .measurement
                .anchors()
                .into_iter()
                .filter(|&(rank, _)| rank > 0 && rank < RANKS)
                .map(|(rank, _)| (rank, RANKS.div_ceil(rank.min(RANKS - rank))))
                .max_by_key(|&(_, need)| need)
                .unwrap_or((0, 1));
            Some((i, rank, need))
        })
        .collect()
}
pub(super) fn unsupported_ranks(
    m: &Model,
    r: &Report,
    edited: &[(usize, u64, u64)],
) -> (BTreeSet<String>, Vec<String>) {
    let mut sparse = BTreeSet::new();
    let mut messages = vec![];
    for &(i, rank, need) in edited {
        let route = &m.routes[i];
        let n = r
            .routes
            .get(&route.name)
            .map_or(0, |row| row.completed.saturating_sub(row.failures));
        if n < need {
            sparse.insert(route.id.clone());
            messages.push(format!(
                "{} has {n} complete responses. The proposed {} needs {need}",
                route.name,
                fit::label(rank)
            ));
        }
    }
    (sparse, messages)
}

// Missing receiver completions can alter every participant sharing an
// actor or a pool. Preserve evidence in disjoint components.
pub(super) fn connected(m: &Model, s: &Scenario, seeds: &BTreeSet<String>) -> BTreeSet<String> {
    if seeds.is_empty() {
        return BTreeSet::new();
    }
    let mut neighbors = vec![vec![]; m.actors.len()];
    let mut add = |a: usize, b: usize| {
        neighbors[a].push(b);
        neighbors[b].push(a);
    };
    for (i, calls) in s.calls.iter().enumerate() {
        for c in calls {
            add(m.routes[i].actor, m.routes[c.target].actor);
        }
    }
    for (i, actor) in m.actors.iter().enumerate() {
        for c in &actor.connections {
            if c.pool.min_size > 0 && m.actors[c.target].is_database() {
                add(i, c.target)
            }
        }
    }
    let mut pending = m
        .routes
        .iter()
        .filter(|r| seeds.contains(&r.id))
        .map(|r| r.actor)
        .collect::<Vec<_>>();
    let mut seen = vec![false; m.actors.len()];
    while let Some(i) = pending.pop() {
        if !seen[i] {
            seen[i] = true;
            pending.extend(&neighbors[i]);
        }
    }
    m.routes
        .iter()
        .filter(|r| seen[r.actor])
        .map(|r| r.id.clone())
        .collect()
}
pub(super) fn affected(
    m: &Model,
    s: &Scenario,
    seeds: &BTreeSet<String>,
    omitted: &BTreeSet<String>,
) -> Vec<invariant::Gap> {
    let ids = connected(m, s, seeds);
    m.routes
        .iter()
        .filter_map(|r| {
            let actor = || m.actors[r.actor].id.clone();
            if omitted.contains(&r.id) {
                Some(invariant::Gap::UnfitRoute {
                    route: r.id.clone(),
                    actor: actor(),
                })
            } else if ids.contains(&r.id) {
                Some(invariant::Gap::CensoredRoute {
                    route: r.id.clone(),
                    actor: actor(),
                })
            } else {
                None
            }
        })
        .collect()
}
pub(super) fn thresholds(m: &Model, s: &Scenario) -> Vec<Threshold> {
    let mut limits = BTreeSet::new();
    for stream in &s.workload {
        if let Some(t) = stream.timeout_ps {
            limits.insert((stream.entry, t));
        }
    }
    for (i, calls) in s.calls.iter().enumerate() {
        let actor = &m.actors[m.routes[i].actor];
        for c in calls {
            limits.insert((c.target, actor.connections[c.connection].timeout_ps));
        }
    }
    limits
        .into_iter()
        .map(|(i, timeout_ps)| Threshold {
            route: m.routes[i].name.clone(),
            timeout_ps,
            response_at_or_after_ppm: m.routes[i].measurement.timeout_bounds(timeout_ps),
        })
        .collect()
}

/// Summaries stay within one timing model and traffic pattern. An
/// unobserved request join has no paired count. It is never zero filled.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub(super) struct Representative {
    model: usize,
    pattern: Pattern,
    repetitions: usize,
    incomplete: usize,
    violations: usize,
    paired_repetitions: usize,
    requests: u64,
    failed_requests: u64,
    new_failures: Option<u64>,
    recoveries: Option<u64>,
    min_net_failures: Option<i64>,
    max_net_failures: Option<i64>,
}
impl Representative {
    fn include(&mut self, r: &Run) {
        self.repetitions += 1;
        self.incomplete += usize::from(!r.insufficient.is_empty());
        self.violations += usize::from(!r.violations.is_empty());
        self.requests += r.requests;
        self.failed_requests += r.failed_requests;
        if let Some(delta) = r.net_failures {
            self.min_net_failures = Some(self.min_net_failures.map_or(delta, |old| old.min(delta)));
            self.max_net_failures = Some(self.max_net_failures.map_or(delta, |old| old.max(delta)));
        }
        if let (Some(added), Some(recovered)) = (r.new_failures, r.recoveries) {
            self.paired_repetitions += 1;
            *self.new_failures.get_or_insert(0) += added;
            *self.recoveries.get_or_insert(0) += recovered;
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub(crate) struct Evidence {
    pub(super) classification: String,
    pub(super) timeout_bounds: Vec<Threshold>,
    pub violations_observed: bool,
    pub(super) by_invariant: BTreeMap<String, String>,
    pub(super) unknown_runs: BTreeMap<String, usize>,
    pub(super) models: Vec<Verified>,
    pub(super) runs: Vec<Run>,
    pub(super) representative: Vec<Representative>,
    pub(super) rejected: Vec<Rejection>,
    pub(super) omitted_routes: BTreeSet<String>,
    pub selected_run: Option<usize>,
    pub(super) untested_models: usize,
    pub(super) skipped_runs: usize,
    pub(super) work: Work,
}
impl Evidence {
    pub(crate) fn omitted_routes(&self) -> &BTreeSet<String> {
        &self.omitted_routes
    }
    pub(crate) fn scope(&self, m: &Model) -> Option<Scope> {
        if self.omitted_routes().is_empty() {
            return None;
        }
        Some(Scope {
            run_id: self.runs.get(self.selected_run?)?.id.clone(),
            omitted_routes: self.omitted_routes.clone(),
            omitted_names: m
                .routes
                .iter()
                .filter(|r| self.omitted_routes.contains(&r.id))
                .map(|r| r.name.clone())
                .collect(),
        })
    }
    pub fn summary(&self) -> String {
        let targeted = self.runs.iter().filter(|r| r.targeted).count();
        let mut line = format!(
            "{} across {} compatible models, {} representative runs, {} targeted tests, {} rejected assumptions",
            self.classification,
            self.models.len(),
            self.runs.len() - targeted,
            targeted,
            self.rejected.len()
        );
        if self.untested_models > 0 || self.skipped_runs > 0 {
            line.push_str(&format!(
                ". {} untested models and {} skipped runs",
                self.untested_models, self.skipped_runs
            ));
        }
        if let Some(run) = self.selected_run.and_then(|i| self.runs.get(i)) {
            line.push_str(&format!(". Showing {} ({:?})", run.id, run.pattern));
            if let (Some(new), Some(recovered), Some(net)) =
                (run.new_failures, run.recoveries, run.net_failures)
            {
                line.push_str(&format!(
                    ". {new} new failures, {recovered} recoveries, net {net:+}"
                ))
            }
        } else if let Some(rejection) = self.rejected.first() {
            line.push_str(&format!(". {}", rejection.reason));
        }
        if let Some(run) = self.runs.iter().find(|r| !r.violations.is_empty())
            && self
                .selected_run
                .is_some_and(|i| self.runs[i].violations.is_empty())
        {
            let (name, v) = run.violations.first_key_value().unwrap();
            line.push_str(&format!(". {name} failed in {}. {}", run.id, v.evidence));
        }
        let losses = self.runs.iter().filter(|r| r.failed_requests > 0).count();
        if losses > 0 {
            let worst = self.runs.iter().max_by_key(|r| r.failed_requests).unwrap();
            line.push_str(&format!(". Requests failed in {losses} of {} runs. Highest count {} of {} under {:?} traffic.",self.runs.len(),worst.failed_requests,worst.requests,worst.pattern));
        }
        line
    }
    // A common original schedule alone cannot align two proposed
    // simulations. They must use the same interpolation and coupling.
    pub fn selected_fit(&self) -> Option<(&str, Option<Curve>, Option<Correlation>)> {
        let run = self.runs.get(self.selected_run?)?;
        let timing = self.models.get(run.model)?;
        Some((
            &timing.pairing_id,
            timing.proposed_curve,
            timing.proposed_correlation,
        ))
    }
    pub(super) fn finish(&mut self, report: &mut Report) {
        let missing_candidates = self.rejected.iter().filter(|r| r.unresolved).count();
        let incomplete = !self.omitted_routes.is_empty()
            || missing_candidates > 0
            || self.untested_models > 0
            || self.skipped_runs > 0
            || self.runs.iter().any(|r| !r.insufficient.is_empty())
            || self.runs.is_empty();
        let mut counts = BTreeMap::<String, usize>::new();
        let mut groups = BTreeMap::<(usize, Pattern), Representative>::new();
        for r in &self.runs {
            if !r.targeted {
                groups
                    .entry((r.model, r.pattern))
                    .or_insert_with(|| Representative {
                        model: r.model,
                        pattern: r.pattern,
                        ..Default::default()
                    })
                    .include(r);
            }
            for name in r.violations.keys() {
                *counts.entry(name.clone()).or_default() += 1;
            }
            for c in &r.checks {
                if c.after == invariant::Outcome::Insufficient {
                    *self.unknown_runs.entry(c.key.clone()).or_default() += 1;
                }
            }
        }
        self.representative = groups.into_values().collect();
        for (key, n) in counts {
            let unknown = self.unknown_runs.get(&key).copied().unwrap_or(0);
            let label = if n == self.runs.len() {
                "consistent_failure"
            } else if n + unknown == self.runs.len() {
                "insufficient_evidence"
            } else {
                "conditional_vulnerability"
            };
            self.by_invariant.insert(key, label.to_owned());
        }
        self.violations_observed =
            !self.by_invariant.is_empty() || !report.findings.violations.is_empty();
        for (key, &n) in &self.unknown_runs {
            if n == self.runs.len() {
                self.by_invariant
                    .insert(key.clone(), "insufficient_evidence".into());
                report
                    .findings
                    .insufficient
                    .push(format!("{key} was unobserved across all {n} runs"));
            }
        }
        if !self.omitted_routes.is_empty() {
            report
                .findings
                .insufficient
                .push(omission_message(&self.omitted_routes));
        }
        self.classification = if self
            .by_invariant
            .values()
            .any(|x| x == "conditional_vulnerability")
        {
            "conditional_vulnerability"
        } else if incomplete
            || self
                .by_invariant
                .values()
                .any(|x| x == "insufficient_evidence")
        {
            "insufficient_evidence"
        } else if self.violations_observed {
            "consistent_failure"
        } else {
            "no_violation_observed"
        }
        .into();
        if self.untested_models + self.skipped_runs > 0 {
            report.findings.insufficient.push(format!(
                "{} timing models and {} planned runs were not tested",
                self.untested_models, self.skipped_runs
            ));
        }
        if let Some(gap) = self.rejected.iter().find(|r| r.unresolved) {
            report.findings.insufficient.push(format!(
                "{missing_candidates} timing hypotheses lack observations. {}",
                gap.reason
            ));
        }
        let mut missing = BTreeSet::new();
        for run in &self.runs {
            for gap in &run.insufficient {
                if !report.findings.insufficient.contains(gap) {
                    missing.insert(gap);
                }
            }
        }
        if let Some(first) = missing.first() {
            report.findings.insufficient.push(format!(
                "{} additional evidence gaps across the study. {first}",
                missing.len()
            ));
        }
    }
}

pub(super) fn detail(
    after: &Report,
    before: Option<&Report>,
    checks: Vec<invariant::Comparison>,
    case: Case,
    fit_id: &str,
) -> Run {
    let mut insufficient = after.findings.insufficient.clone();
    let mut run = Run {
        id: format!(
            "{}-{:?}-{}{}",
            fit_id,
            case.pattern,
            case.repetition,
            case.gap.map(|t| format!("-{t}")).unwrap_or_default()
        )
        .to_ascii_lowercase(),
        model: case.model,
        pattern: case.pattern,
        repetition: case.repetition,
        targeted: case.gap.is_some(),
        burst_gap_ps: case.gap,
        requests: after.requests,
        failed_requests: after.failed_requests,
        baseline_failed_requests: None,
        new_failures: None,
        recoveries: None,
        net_failures: None,
        first_new_failure: None,
        first_recovery: None,
        violations: after
            .findings
            .violations
            .iter()
            .map(|(key, v)| {
                (
                    key.clone(),
                    Witness {
                        first_ps: v.first_ps,
                        occurrences: v.occurrences,
                        evidence: v.evidence.clone(),
                    },
                )
            })
            .collect(),
        introduced: invariant::changes(&checks, invariant::Change::Introduced),
        resolved: invariant::changes(&checks, invariant::Change::Resolved),
        checks,
        insufficient: vec![],
    };
    if let Some(before) = before {
        run.baseline_failed_requests = Some(before.failed_requests);
        run.net_failures = Some(after.failed_requests as i64 - before.failed_requests as i64);
        insufficient.extend(
            before
                .findings
                .insufficient
                .iter()
                .map(|s| format!("Original deployment. {s}")),
        );
        if let Some((new, recovered, first_new, first_recovery)) =
            paired::differences(before, after)
        {
            run.new_failures = Some(new);
            run.recoveries = Some(recovered);
            run.first_new_failure = first_new;
            run.first_recovery = first_recovery;
        } else {
            insufficient.push(
                "The individual request comparison exceeded retained failure identities".into(),
            );
        }
    }
    run.insufficient = insufficient;
    run
}

pub(super) fn unsupported(
    m: &Model,
    s: &Scenario,
    rules: &Rules,
    mut evidence: Evidence,
) -> Result<Selection, String> {
    let mut findings = invariant::static_checks(m, s)?;
    findings.gap(
        invariant::Gap::Unfit,
        evidence.rejected.first().map_or_else(
            || "No complete timing model and traffic pattern within the study budget".into(),
            |r| format!("No compatible timing model. {}", r.reason),
        ),
    );
    invariant::Windows::new(rules).finish(m, 0, false, &mut findings, |_| {});
    let mut report = Report {
        scenario: s.name.clone(),
        seed: s.seed,
        tick_ps: 0,
        requests: 0,
        failed_requests: 0,
        operations: 0,
        peak_live_operations: 0,
        operation_ps: 0,
        occupancy_ps: 0,
        routes: Default::default(),
        peak_connections: Default::default(),
        findings,
        snapshot: None,
        calibration: None,
        scans: 0,
        replay_scans: 0,
        root_failures: vec![],
    };
    evidence.finish(&mut report);
    report.calibration = Some(evidence);
    Ok(Selection {
        scenario: None,
        report,
        digest: None,
    })
}
