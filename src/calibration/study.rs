use super::*;
use fit::{Candidate, Check};
use sha2::{Digest, Sha256};

#[derive(Clone, Debug, Deserialize, Serialize)]
struct Assumptions {
    #[serde(rename = "fallback_curve")]
    curve: Curve,
    correlation: Correlation,
    lead_percent: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    sequential_route: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
struct Rejection {
    assumptions: Assumptions,
    reason: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
struct Verified {
    assumptions: Assumptions,
    passes: usize,
    checks: BTreeMap<String, Check>,
    fit_id: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
struct Witness {
    first_ms: Option<u64>,
    occurrences: u64,
    evidence: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
struct Trial {
    model: usize,
    seed: u64,
    baseline_failed_requests: u64,
    baseline_insufficient: Vec<String>,
    failed_requests: u64,
    violations: BTreeMap<String, Witness>,
    introduced: Vec<String>,
    resolved: Vec<String>,
    insufficient: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct Evidence {
    pub baseline: String,
    pub classification: String,
    pub by_invariant: BTreeMap<String, String>,
    unknown_trials: BTreeMap<String, usize>,
    pub next_measurement: Option<String>,
    models: Vec<Verified>,
    trials: Vec<Trial>,
    rejected: Vec<Rejection>,
    pub selected_trial: Option<usize>,
    pub untested_models: usize,
}
impl Evidence {
    pub fn summary(&self) -> String {
        let mut line = format!(
            "{} across {} compatible model(s), {} paired runs, {} rejected",
            self.classification,
            self.models.len(),
            self.trials.len(),
            self.rejected.len()
        );
        if self.untested_models > 0 {
            line.push_str(&format!(", {} untested", self.untested_models));
        }
        if let Some(i) = self.selected_trial {
            let trial = &self.trials[i];
            let h = &self.models[trial.model].assumptions;
            line.push_str(&format!(
                ". Showing trial {i}, seed {}, {}% lead, {:?} ranks",
                trial.seed, h.lead_percent, h.correlation
            ));
            if let Some(name) = &h.sequential_route {
                line.push_str(&format!(", {name} at 100% lead"));
            }
            let mut active = vec![];
            for curve in self.models[trial.model]
                .checks
                .values()
                .filter_map(|c| c.curve)
            {
                if !active.contains(&curve) {
                    active.push(curve);
                }
            }
            if !active.is_empty() {
                line.push_str(&format!(", curves {active:?}"));
            }
        } else if let Some(reason) = self.rejected.first() {
            line.push_str(&format!(". {}", reason.reason));
        }
        line
    }
    pub fn missing(&self) -> Option<&str> {
        let trial = self.trials.get(self.selected_trial?)?;
        trial
            .insufficient
            .first()
            .or_else(|| trial.baseline_insufficient.first())
            .map(String::as_str)
    }
    pub fn selected_fit(&self) -> Option<&str> {
        let trial = self.trials.get(self.selected_trial?)?;
        Some(&self.models.get(trial.model)?.fit_id)
    }
}

pub(crate) struct Study {
    baseline: Model,
    rules: Rules,
    models: Vec<Candidate>,
    evidence: Evidence,
}
pub(crate) enum Selection {
    Run(Box<Scenario>),
    Unfit(Box<Report>),
}

fn signature(
    m: &Model,
) -> Vec<(
    &str,
    crate::input::Protocol,
    &Option<crate::input::timing::Measurement>,
)> {
    m.routes
        .iter()
        .map(|r| (r.name.as_str(), r.protocol(), &r.measurement))
        .collect()
}

fn assumptions(m: &Model, s: &Scenario) -> Result<(Vec<Assumptions>, usize), String> {
    let mut multiple = false;
    let mut observed = 0;
    let mut nonleaf = false;
    let mut curved = false;
    for (i, r) in m.routes.iter().enumerate() {
        if let Some(profile) = &r.measurement {
            nonleaf |= !s.calls[i].is_empty();
            observed += usize::from(!profile.is_empirical() || profile.anchors().len() > 1);
            curved |= profile.needs_curve();
        }
        multiple |= s.calls[i].iter().any(|c| c.count > 1);
    }
    let curves = if curved {
        vec![Curve::Exponential, Curve::Power]
    } else {
        vec![Curve::Exponential]
    };
    let leads =
        m.calibration
            .lead_percent
            .as_deref()
            .unwrap_or(if nonleaf { &[0, 50, 100] } else { &[0] });
    let correlations = m.calibration.correlation.as_deref().unwrap_or(
        if observed > 1 || (multiple && observed > 0) {
            &[
                Correlation::Independent,
                Correlation::Aligned,
                Correlation::Staggered,
            ]
        } else {
            &[Correlation::Independent]
        },
    );
    let mut result = vec![];
    if leads.len()
        * correlations.len()
        * curves.len()
        * m.calibration.seeds.as_ref().map_or(1, Vec::len)
        > 64
    {
        return Err(
            "calibration exceeds 64 trials. Reduce the seed, lead or correlation lists".into(),
        );
    }
    for curve in curves {
        for &correlation in correlations {
            for &lead_percent in leads {
                result.push(Assumptions {
                    curve,
                    correlation,
                    lead_percent,
                    sequential_route: None,
                });
            }
        }
    }
    // A caller can issue a dependency late while a sibling issues it
    // immediately. Uniform leads would miss their collision entirely.
    let parents: Vec<_> = m
        .routes
        .iter()
        .enumerate()
        .filter(|(i, r)| r.measurement.is_some() && !s.calls[*i].is_empty())
        .collect();
    if parents.len() > 1 && leads.contains(&0) && leads.contains(&100) {
        let templates: Vec<_> = result
            .iter()
            .filter(|h| h.lead_percent == 0)
            .cloned()
            .collect();
        let limit = 64 / m.calibration.seeds.as_ref().map_or(1, Vec::len);
        let total = result.len() + parents.len() * templates.len();
        for (_, route) in parents {
            for h in &templates {
                if result.len() == limit {
                    return Ok((result, total - limit));
                }
                result.push(Assumptions {
                    sequential_route: Some(route.name.clone()),
                    ..h.clone()
                });
            }
        }
    }
    Ok((result, 0))
}

impl Study {
    pub fn prepare(
        m: Model,
        rules: Rules,
        candidate: &Model,
        validate_only: bool,
        tick: impl Fn(u64) -> Result<(), String>,
    ) -> Result<Self, String> {
        if signature(&m) != signature(candidate) {
            return Err("baseline_scene must preserve route identities, protocols and latency_ms measurements".into());
        }
        let b = baseline(&m)?;
        let caps = timeouts(&m, b)?;
        let mut evidence = Evidence {
            baseline: b.name.clone(),
            classification: String::new(),
            by_invariant: BTreeMap::new(),
            unknown_trials: BTreeMap::new(),
            next_measurement: None,
            models: vec![],
            trials: vec![],
            rejected: vec![],
            selected_trial: None,
            untested_models: 0,
        };
        let mut models = vec![];
        let (hypotheses, untested) = assumptions(&m, b)?;
        evidence.untested_models = untested;
        let knots: usize = m
            .routes
            .iter()
            .filter_map(|r| r.measurement.as_ref())
            .map(|r| r.anchors().len())
            .sum();
        if knots * hypotheses.len() > 250_000 {
            return Err(
                "calibration evidence exceeds 250000 measured anchors across models".into(),
            );
        }
        let mut retained = 0usize;
        for h in hypotheses {
            let mut plans = vec![];
            for (route, &cap) in m.routes.iter().zip(&caps) {
                plans.push(if let Some(p) = &route.measurement {
                    let timeout_ms = cap.ok_or_else(|| {
                        format!("{} requires a reachable baseline and timeout", route.name)
                    })?;
                    let profile = p
                        .compile(timeout_ms, h.curve)
                        .map_err(|e| format!("{}.latency_ms: {e}", route.name))?;
                    Some(Rule {
                        timeout_ms,
                        profile: Some(profile),
                        pending: false,
                        queue_work: None,
                        floor_ms: 0,
                        bins: vec![],
                    })
                } else {
                    None
                });
            }
            if validate_only {
                break;
            }
            let init = Fit {
                curve: h.curve,
                correlation: h.correlation,
                lead_percent: h.lead_percent,
                sequential_route: h
                    .sequential_route
                    .as_ref()
                    .and_then(|route| m.routes.iter().position(|r| &r.name == route)),
                rules: plans,
                evidence: None,
            };
            match fit::calibrate(&m, b, &rules, init, &tick)? {
                Ok(fitted) => {
                    retained += fitted
                        .fit
                        .rules
                        .iter()
                        .flatten()
                        .map(|r| r.bins.len())
                        .sum::<usize>();
                    if retained > 2_000_000 {
                        return Err("calibration exceeds two million fitted bins".into());
                    }
                    let fit_id = fingerprint(&fitted.fit, &m)?;
                    evidence.models.push(Verified {
                        assumptions: h,
                        passes: fitted.passes,
                        checks: fitted.checks.clone(),
                        fit_id,
                    });
                    models.push(fitted);
                }
                Err(reason) => evidence.rejected.push(Rejection {
                    assumptions: h,
                    reason,
                }),
            }
        }
        Ok(Self {
            baseline: m,
            rules,
            models,
            evidence,
        })
    }

    pub fn select(
        &self,
        m: &Model,
        s: &Scenario,
        rules: &Rules,
        trial: Option<usize>,
        tick: impl Fn(u64) -> Result<(), String>,
    ) -> Result<Selection, String> {
        let mut evidence = self.evidence.clone();
        let static_checks = invariant::static_checks(m, s)?;
        if self.models.is_empty() {
            evidence.classification = "insufficient_evidence".into();
            evidence.next_measurement = Some(
                "Check the baseline load, measurement boundaries and required dependency ordering."
                    .into(),
            );
            for k in static_checks.violations.keys() {
                evidence
                    .by_invariant
                    .insert(k.clone(), "configuration_violation".into());
            }
            let mut findings = static_checks;
            findings.insufficient.push(evidence.summary());
            return Ok(Selection::Unfit(Box::new(Report {
                scenario: s.name.clone(),
                seed: s.seed,
                calibration: Some(evidence),
                findings,
                tick_ms: 0,
                requests: 0,
                failed_requests: 0,
                operations: 0,
                peak_live_operations: 0,
                operation_ms: 0,
                occupancy_ms: 0,
                routes: BTreeMap::new(),
                peak_connections: BTreeMap::new(),
                snapshot: None,
            })));
        }
        let candidate_caps = super::timeouts(m, s)?;
        let mut best = None;
        let mut counts = BTreeMap::new();
        let mut evidence_keys = 0;
        for (index, candidate) in self.models.iter().enumerate() {
            let mut base = baseline(&self.baseline)?.clone();
            base.events.clear();
            base.timing = Some(candidate.fit.clone());
            let mut extrapolations = vec![];
            for (i, &cap) in candidate_caps.iter().enumerate() {
                if let Some(rule) = &candidate.fit.rules[i]
                    && cap.is_some_and(|t| t > rule.timeout_ms)
                {
                    let name = &m.routes[i].name;
                    if candidate.checks[name].censored > 0
                        || rule.profile.as_ref().unwrap().max() == rule.timeout_ms
                    {
                        extrapolations.push(format!("{name}: baseline observations stop at {}ms. Measure the uncensored tail before claiming recovery at a longer timeout",rule.timeout_ms));
                    }
                }
            }
            let mut change = s.clone();
            change.timing = Some(candidate.fit.clone());
            for &seed in m.calibration.seeds.as_deref().unwrap_or(&[s.seed]) {
                base.seed = seed;
                change.seed = seed;
                let before = world::execute(
                    &self.baseline,
                    &base,
                    &self.rules,
                    None,
                    None,
                    None,
                    |k, _| tick(k.now),
                )?;
                let mut after =
                    world::execute(m, &change, rules, None, None, None, |k, _| tick(k.now))?;
                after
                    .findings
                    .insufficient
                    .extend(extrapolations.iter().cloned());
                let old = &before.findings.violations;
                let new = &after.findings.violations;
                evidence_keys = before.findings.check_limit(evidence_keys)?;
                evidence_keys = after.findings.check_limit(evidence_keys)?;
                let introduced: Vec<_> = new
                    .keys()
                    .filter(|k| before.findings.supports_absence(k))
                    .cloned()
                    .collect();
                let resolved = old
                    .keys()
                    .filter(|k| after.findings.supports_absence(k))
                    .cloned()
                    .collect();
                let violations = new
                    .iter()
                    .map(|(key, v)| {
                        *counts.entry(key.clone()).or_insert(0usize) += 1;
                        (
                            key.clone(),
                            Witness {
                                first_ms: v.first_ms,
                                occurrences: v.occurrences,
                                evidence: v.evidence.clone(),
                            },
                        )
                    })
                    .collect();
                let score = (
                    !introduced.is_empty(),
                    !new.is_empty(),
                    !after.findings.insufficient.is_empty(),
                    after.failed_requests,
                    new.len(),
                );
                if best.is_none_or(|old| score > old) {
                    best = Some(score);
                    evidence.selected_trial = Some(evidence.trials.len());
                }
                evidence.trials.push(Trial {
                    model: index,
                    seed,
                    baseline_failed_requests: before.failed_requests,
                    baseline_insufficient: before.findings.insufficient,
                    failed_requests: after.failed_requests,
                    violations,
                    introduced,
                    resolved,
                    insufficient: after.findings.insufficient,
                });
            }
        }
        let incomplete = evidence.untested_models > 0
            || evidence
                .trials
                .iter()
                .any(|t| !t.insufficient.is_empty() || !t.baseline_insufficient.is_empty());
        for (name, n) in counts {
            let unknown = evidence
                .trials
                .iter()
                .filter(|t| {
                    !t.violations.contains_key(&name)
                        && !invariant::sufficient(&t.insufficient, &name)
                })
                .count();
            if unknown > 0 {
                evidence.unknown_trials.insert(name.clone(), unknown);
            }
            let label = if static_checks.violations.contains_key(&name) {
                "configuration_violation"
            } else if unknown > 0 && n + unknown == evidence.trials.len() {
                "insufficient_evidence"
            } else if n == evidence.trials.len() {
                "consistent_failure"
            } else {
                "conditional_vulnerability"
            };
            evidence.by_invariant.insert(name, label.into());
        }
        let has = |kind: &str| evidence.by_invariant.values().any(|v| v == kind);
        let outcome = if has("conditional_vulnerability") {
            evidence.next_measurement=Some("Measure first downstream dispatch relative to worker admission and collect paired parent and child timings near the deadline.".into());
            "conditional_vulnerability"
        } else if has("consistent_failure") {
            "consistent_failure"
        } else if has("configuration_violation") {
            "configuration_violation"
        } else if incomplete {
            evidence.next_measurement=Some("Inspect missing trial evidence and untested schedules before interpreting a change.".into());
            "insufficient_evidence"
        } else {
            "no_violation_observed"
        };
        evidence.classification = outcome.into();
        if let Some(i) = trial {
            if i >= evidence.trials.len() {
                return Err(format!(
                    "trial must be between 0 and {}",
                    evidence.trials.len() - 1
                ));
            }
            evidence.selected_trial = Some(i);
        }
        let winner = &evidence.trials[evidence.selected_trial.unwrap()];
        let mut selected = s.clone();
        selected.seed = winner.seed;
        let mut fit = self.models[winner.model].fit.clone();
        fit.evidence = Some(evidence);
        selected.timing = Some(fit);
        Ok(Selection::Run(Box::new(selected)))
    }
}

pub(crate) fn fingerprint(fit: &Fit, m: &Model) -> Result<String, String> {
    let mut digest = Sha256::new();
    digest.update(
        serde_json::to_vec(&(
            fit.curve,
            fit.correlation,
            fit.lead_percent,
            fit.sequential_route,
            &fit.rules,
        ))
        .map_err(|e| e.to_string())?,
    );
    for route in &m.routes {
        if let Some(p) = &route.measurement {
            digest.update(serde_json::to_vec(&(&route.name, p)).map_err(|e| e.to_string())?);
        }
    }
    Ok(format!("{:x}", digest.finalize()))
}
