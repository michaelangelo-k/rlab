//! Infer schedules from observed joins. An observation constrains elapsed
//! time at the receiver. Neither transit to it nor a caller's timeout is an
//! observation of how long it took the receiver to produce a response.
use super::*;
use crate::input::ms;

pub(super) const MAX_BINS: usize = 4096;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Anchor {
    percentile: String,
    measured_ps: u64,
    below: u64,
    through: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Check {
    observations: u64,
    retained: usize,
    required_observations: u64,
    censored: u64,
    failed: u64,
    required_floor_ps: u64,
    upper_ps: u64,
    anchors: Vec<Anchor>,
}

pub(super) struct Candidate {
    pub fit: Fit,
    pub checks: BTreeMap<String, Check>,
    pub passes: usize,
}

pub(super) fn depths(s: &Scenario) -> Vec<usize> {
    fn depth(i: usize, s: &Scenario, cache: &mut [usize]) -> usize {
        if cache[i] == 0 {
            cache[i] = 1 + s.calls[i]
                .iter()
                .map(|c| depth(c.target, s, cache))
                .max()
                .unwrap_or(0);
        }
        cache[i]
    }
    let mut result = vec![0; s.calls.len()];
    for w in &s.workload {
        depth(w.entry, s, &mut result);
    }
    result
}

// A short-timeout client must never cap another client's response model.
// The two tails are modelling assumptions, separate from the observed ranks.
pub(super) fn upper(m: &Measurement, curve: Curve) -> u64 {
    let (rank, x) = *m.anchors().last().unwrap();
    if rank == RANKS || curve == Curve::Linear {
        x
    } else {
        x.saturating_mul(2).clamp(1, crate::input::DAY)
    }
}

fn adjust(
    rule: &mut Rule,
    row: &mut Observations,
    measurement: &Measurement,
    curve: Curve,
) -> Result<(), String> {
    rule.pending = false;
    let mut samples = std::mem::take(&mut row.samples).into_vec();
    if samples.is_empty() {
        return Err(format!(
            "no complete receiver responses ({} failed, {} censored)",
            row.failed, row.censored
        ));
    }
    rule.floor_ps = samples.iter().map(|s| s.wait + s.critical).min().unwrap();
    rule.profile = Some(measurement.with_floor(rule.upper_ps, curve, rule.floor_ps)?);
    let target = rule.profile.as_ref().unwrap();
    if samples.iter().all(|s| s.wait == 0 && s.critical == 0) {
        rule.bins.clear();
        return Ok(());
    }
    let mut draws: Vec<_> = samples.iter().map(|p| p.draw).collect();
    draws.sort_unstable();
    samples.sort_unstable_by_key(|p| (p.wait + p.critical, p.wait, p.draw));
    // The dependency cost comes from the actual join for a request. Pair
    // order statistics only after accounting for interactions on that path.
    let mut points = vec![];
    for (draw, x) in draws.into_iter().zip(samples) {
        let parent = target.sample(draw);
        if parent < x.wait + x.critical {
            return Err(format!(
                "Required path {}ms plus admission {}ms exceeds the paired response of {}ms",
                ms(x.critical),
                ms(x.wait),
                ms(parent)
            ));
        }
        if points
            .last()
            .is_none_or(|p: &Schedule| p.wait != x.wait || p.critical != x.critical)
        {
            points.push(Schedule {
                from: draw,
                wait: x.wait,
                critical: x.critical,
            });
        }
    }
    points[0].from = 0;
    points.dedup_by_key(|p| p.from);
    let n = points.len().min(MAX_BINS);
    rule.bins = (0..n).map(|i| points[i * points.len() / n]).collect();
    rule.check()
}

pub(super) fn label(rank: u64) -> String {
    let s = format!("p{}.{:010}", rank / (RANKS / 100), rank % (RANKS / 100));
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

fn verify(measured: &Measurement, rule: &Rule, row: &Observations) -> Result<Check, String> {
    let n = row.count;
    if n == 0 {
        return Err(format!(
            "no complete receiver responses ({} failed, {} censored)",
            row.failed, row.censored
        ));
    }
    let mut required = 1;
    let (mut below, mut through) = (0, 0);
    let mut anchors = vec![];
    for (j, (rank, x)) in measured.anchors().into_iter().enumerate() {
        below += row.counts[2 * j];
        through += row.counts[2 * j + 1];
        // Never extrapolate rank uncertainty past the observed population.
        // Endpoint constraints are one sided: a sample need not hit the max.
        let compatible = if rank == 0 {
            below == 0
        } else if rank == RANKS {
            through == n
        } else {
            let need = RANKS.div_ceil((RANKS - rank).min(rank));
            required = required.max(need);
            if n < need {
                return Err(format!(
                    "{n} observations cannot resolve {}. At least {need} observations are needed",
                    label(rank)
                ));
            }
            let k = (u128::from(n) * u128::from(rank)).div_ceil(u128::from(RANKS)) as u64;
            let p = rank as f64 / RANKS as f64;
            let h = (3.0 * (n as f64 * p * (1.0 - p)).sqrt()).ceil() as u64;
            below < (k + h).min(n) && through >= k.saturating_sub(h).max(1)
        };
        if !compatible {
            return Err(format!(
                "{} expects {}ms. Of {n} responses, {below} fell below the lower limit and {through} met the upper limit",
                label(rank),
                ms(x)
            ));
        }
        anchors.push(Anchor {
            percentile: label(rank),
            measured_ps: x,
            below,
            through,
        });
    }
    // Censoring can bias the entire conditional distribution. Retain the
    // candidate as incomplete evidence, never turn unobserved work into 0.
    Ok(Check {
        observations: n,
        required_observations: required,
        retained: row.samples.len(),
        censored: row.censored,
        failed: row.failed,
        required_floor_ps: rule.floor_ps,
        upper_ps: rule.upper_ps,
        anchors,
    })
}

pub(super) fn fixed(measurement: &Measurement) -> bool {
    !measurement.needs_curve()
}

// Earliest release, resource hold and mandatory work after release of
// the permit. Copies share these bounds regardless of declaration style.
struct Demand {
    earliest: u64,
    tail: u64,
    duration: u64,
    copies: usize,
}

// For any subset of mandatory jobs, one permit must serve at least
// ceil(count / capacity) jobs. Use the same subset for the earliest
// start, shortest hold and shortest continuation on each prefix.
fn prefix_bound(jobs: &[Demand], capacity: usize) -> u64 {
    let mut count = 0;
    let mut area = 0u128;
    let mut bound = 0;
    let (mut earliest, mut duration, mut tail) = (u64::MAX, u64::MAX, u64::MAX);
    for job in jobs {
        earliest = earliest.min(job.earliest);
        duration = duration.min(job.duration);
        tail = tail.min(job.tail);
        area += u128::from(job.duration) * job.copies as u128;
        count += job.copies;
        let waves = duration.saturating_mul(count.div_ceil(capacity) as u64);
        let average = area
            .div_ceil(capacity as u128)
            .try_into()
            .unwrap_or(u64::MAX);
        bound = bound.max(
            earliest
                .saturating_add(waves.max(average))
                .saturating_add(tail),
        );
    }
    bound
}

fn completion(jobs: &mut [Demand], capacity: usize) -> u64 {
    use std::cmp::Reverse;

    // Cover long holds, late releases and long continuations. Within a
    // shared release or continuation, count long holds separately too.
    // Three sorts over declarations avoid expanding copies or enumerating
    // every subset. Tie keys depend only on the demand.
    let timing = |j: &Demand| Reverse((j.duration, j.earliest, j.tail));
    jobs.sort_unstable_by_key(timing);
    let mut bound = prefix_bound(jobs, capacity);
    // Include each path even if a different job starts later and a
    // third job holds the resource longer. Count equal demands together.
    for group in jobs.chunk_by(|x, y| timing(x) == timing(y)) {
        bound = bound.max(prefix_bound(group, capacity));
    }
    jobs.sort_unstable_by_key(|j| Reverse((j.earliest, j.duration, j.tail)));
    bound = bound.max(prefix_bound(jobs, capacity));
    for group in jobs.chunk_by(|x, y| x.earliest == y.earliest) {
        bound = bound.max(prefix_bound(group, capacity));
    }
    jobs.sort_unstable_by_key(|j| Reverse((j.tail, j.duration, j.earliest)));
    bound = bound.max(prefix_bound(jobs, capacity));
    for group in jobs.chunk_by(|x, y| x.tail == y.tail) {
        bound = bound.max(prefix_bound(group, capacity));
    }
    bound
}

// A join waits for every mandatory call. Each call needs both a client
// lease (from dispatch through transit and reply) and a receiver worker
// (from arrival through reply). Bound their use independently.
fn join(m: &Model, s: &Scenario, i: usize, steps: &[usize], from: &[u64], tail: &[u64]) -> u64 {
    let calls = &s.calls[i];
    let links = &m.actors[m.routes[i].actor].connections;
    let mut workers = BTreeMap::<usize, Vec<Demand>>::new();
    let mut pools = BTreeMap::<usize, Vec<Demand>>::new();
    for &j in steps {
        let c = &calls[j];
        if c.probability_ppm != 1_000_000 {
            continue;
        }
        let link = &links[c.connection];
        let duration = m.routes[c.target].latency.min();
        let transit = link.network_ps.min();
        // One step needs no grouping. Its copies may still need several waves.
        if steps.len() == 1 {
            let dst = &m.actors[link.target];
            let waves = c.count.div_ceil(dst.workers * dst.replicas) as u64;
            let pool_waves = c.count.div_ceil(link.pool.size) as u64;
            let span = transit
                .saturating_add(duration.saturating_mul(waves))
                .max(transit.saturating_add(duration).saturating_mul(pool_waves));
            return from[j].saturating_add(span).saturating_add(tail[j]);
        }
        if duration > 0 {
            workers.entry(link.target).or_default().push(Demand {
                earliest: from[j].saturating_add(transit),
                tail: tail[j],
                duration,
                copies: c.count,
            });
        }
        pools.entry(c.connection).or_default().push(Demand {
            earliest: from[j],
            tail: tail[j],
            duration: transit.saturating_add(duration),
            copies: c.count,
        });
    }
    let mut required = 0;
    for (actor, mut jobs) in workers {
        let dst = &m.actors[actor];
        required = required.max(completion(&mut jobs, dst.workers * dst.replicas));
    }
    for (connection, mut jobs) in pools {
        required = required.max(completion(&mut jobs, links[connection].pool.size));
    }
    required
}

// Forward joins bound when a call may start. Reverse joins bound how
// much work remains after it replies. Carry waves through every join,
// including a group of prerequisites that themselves share capacity.
fn critical(m: &Model, s: &Scenario, i: usize) -> u64 {
    let count = s.calls[i].len();
    let gates = &s.gates[i];
    let zero = vec![0; count];
    if gates.is_empty() {
        return join(m, s, i, &(0..count).collect::<Vec<_>>(), &zero, &zero);
    }
    let mut before: Vec<_> = gates
        .iter()
        .map(|g| Vec::with_capacity(g.prerequisites))
        .collect();
    let mut ready: Vec<_> = (0..count)
        .filter(|&j| gates[j].prerequisites == 0)
        .collect();
    let mut order = Vec::with_capacity(count);
    let mut from = vec![0; count];
    while let Some(j) = ready.pop() {
        order.push(j);
        from[j] = join(m, s, i, &before[j], &from, &zero);
        for &k in &gates[j].unlocks {
            before[k].push(j);
            if before[k].len() == gates[k].prerequisites {
                ready.push(k);
            }
        }
    }
    let mut tail = vec![0; count];
    for &j in order.iter().rev() {
        tail[j] = join(m, s, i, &gates[j].unlocks, &zero, &tail);
    }
    join(m, s, i, &order, &from, &tail)
}

pub(super) fn isolated(m: &Model, s: &Scenario, mut fit: Fit) -> Result<Candidate, String> {
    let mut checks = BTreeMap::new();
    for (i, rule) in fit.rules.iter_mut().enumerate() {
        let Some(rule) = rule else { continue };
        let route = &m.routes[i];
        let cost = critical(m, s, i);
        // All input measurements are at most one day. Saturation is
        // therefore always incompatible with the supplied latency.
        if cost == u64::MAX {
            return Err("dependency path exceeds time range".into());
        }
        if cost > route.latency.min() {
            return Err(format!(
                "{} needs at least {}ms for mandatory dependencies, exceeding its fixed response of {}ms",
                route.name,
                ms(cost),
                ms(route.latency.min())
            ));
        }
        rule.floor_ps = cost;
        if cost > 0 {
            rule.bins = vec![Schedule {
                from: 0,
                wait: 0,
                critical: cost,
            }]
        }
        rule.check()?;
        checks.insert(
            route.name.clone(),
            Check {
                observations: 0,
                retained: 0,
                required_observations: 0,
                failed: 0,
                censored: 0,
                required_floor_ps: cost,
                upper_ps: rule.upper_ps,
                anchors: route
                    .measurement
                    .anchors()
                    .into_iter()
                    .map(|(rank, x)| Anchor {
                        percentile: label(rank),
                        measured_ps: x,
                        below: 0,
                        through: 0,
                    })
                    .collect(),
            },
        );
    }
    Ok(Candidate {
        fit,
        checks,
        passes: 0,
    })
}

pub(super) struct Issue {
    pub reason: String,
    pub unresolved: bool,
}
impl Issue {
    pub fn incompatible(reason: String) -> Self {
        Self {
            reason,
            unresolved: false,
        }
    }
    fn observed(label: &str, reason: String, m: &Measurement, row: &Observations) -> Self {
        let unresolved = row.count == 0
            || m.anchors().into_iter().any(|(rank, _)| {
                rank > 0 && rank < RANKS && row.count < RANKS.div_ceil((RANKS - rank).min(rank))
            });
        Self {
            reason: format!("{label}: {reason}"),
            unresolved,
        }
    }
}
pub(super) fn calibrate(
    m: &Model,
    baseline: &Scenario,
    rules: &Rules,
    mut fit: Fit,
    work: &mut Work,
    tick: &impl Fn(u64) -> Result<(), String>,
) -> Result<Result<Candidate, Issue>, String> {
    let mut s = baseline.clone();
    s.events.clear();
    let depths = depths(&s);
    let mut passes = 0;
    let levels: BTreeSet<_> = depths.iter().copied().filter(|&d| d > 0).collect();
    for rule in fit.rules.iter_mut().flatten() {
        rule.pending = true
    }
    s.timing = Some(fit);
    let mut run = |s: &Scenario| -> Result<Probe, String> {
        if work.calibration_passes >= Work::FIT_PASSES || !work.permits(1, 1) {
            return Err("calibration budget exhausted".into());
        }
        work.calibration_passes += 1;
        passes += 1;
        let mut probe = Probe::new(m, s.timing.as_ref().unwrap());
        let report = world::profile(m, s, rules, &mut probe, tick)?;
        work.account(&report);
        if !work.permits(0, 0) {
            return Err("calibration budget exhausted".into());
        }
        Ok(probe)
    };
    for level in levels {
        let mut probe = run(&s)?;
        let current = s.timing.as_mut().unwrap();
        for (i, rule) in current.rules.iter_mut().enumerate() {
            if depths[i] == level
                && let Some(rule) = rule
                && let Err(e) = adjust(
                    rule,
                    &mut probe.rows[i],
                    &m.routes[i].measurement,
                    current.curve,
                )
            {
                let r = &m.routes[i];
                return Ok(Err(Issue::observed(
                    &r.name,
                    e,
                    &r.measurement,
                    &probe.rows[i],
                )));
            }
        }
    }
    for iteration in 0..=3 {
        // Validate on fresh draws. If a repair was necessary, its new
        // schedule must pass together with every other route.
        s.seed += 1;
        let mut probe = run(&s)?;
        let current = s.timing.as_mut().unwrap();
        let mut checks = BTreeMap::new();
        let mut repaired = false;
        for (i, rule) in current.rules.iter_mut().enumerate() {
            let Some(rule) = rule else { continue };
            let route = &m.routes[i];
            match verify(&route.measurement, rule, &probe.rows[i]) {
                Ok(check) => {
                    checks.insert(route.name.clone(), check);
                }
                Err(e) => {
                    let issue = Issue::observed(&route.name, e, &route.measurement, &probe.rows[i]);
                    if iteration == 3 || issue.unresolved {
                        return Ok(Err(issue));
                    }
                    if let Err(why) =
                        adjust(rule, &mut probe.rows[i], &route.measurement, current.curve)
                    {
                        return Ok(Err(Issue::incompatible(format!("{}: {why}", route.name))));
                    }
                    repaired = true;
                }
            }
        }
        if !repaired {
            return Ok(Ok(Candidate {
                fit: s.timing.take().unwrap(),
                checks,
                passes,
            }));
        }
    }
    unreachable!()
}
impl Check {
    pub(super) fn incomplete(&self) -> bool {
        self.censored != 0 || self.failed != 0
    }
}
