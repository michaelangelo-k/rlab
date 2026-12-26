//! A pass observes the actual join, including blocking on connections,
//! transit, retries and prerequisites. A second execution tests the fit.
use super::*;

pub(super) const MAX_BINS: usize = 4096;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Check {
    boundary: Boundary,
    pub curve: Option<Curve>,
    observations: u64,
    retained: usize,
    pub censored: u64,
    timeout_ms: u64,
    timeout_bounds_ppm: (u64, u64),
    required_floor_ms: u64,
    max_paired_error_ms: u64,
    queue_work_ms: Option<u64>,
    // ppm rank, measured ms, reconstructed ms
    anchors: Vec<(u64, u64, u64)>,
}

pub(super) struct Candidate {
    pub fit: Fit,
    pub checks: BTreeMap<String, Check>,
    pub passes: usize,
}

fn depths(s: &Scenario) -> Vec<usize> {
    // Call DAGs have already passed the depth and cycle checks.
    fn depth(i: usize, s: &Scenario, cache: &mut [usize]) -> usize {
        if cache[i] == 0 {
            cache[i] = 1 + s.calls[i]
                .iter()
                .filter(|c| c.probability_ppm > 0)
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

fn adjust(
    rule: &mut Rule,
    row: &mut Observations,
    measurement: &crate::input::timing::Measurement,
    curve: Curve,
) -> Result<(), String> {
    rule.pending = false;
    rule.queue_work = None;
    let samples = &mut row.samples;
    if samples.is_empty() {
        return Err(format!(
            "no successful baseline responses ({} failed)",
            row.failed
        ));
    }
    rule.floor_ms = samples.iter().map(|p| p.wait + p.critical).min().unwrap();
    rule.profile = Some(measurement.with_floor(rule.timeout_ms, curve, rule.floor_ms)?);
    let target = rule.profile.as_ref().unwrap();
    if samples.iter().all(|p| p.wait == 0 && p.critical == 0) {
        rule.bins.clear();
        return Ok(());
    }
    let mut draws: Vec<_> = samples.iter().map(|p| p.draw).collect();
    draws.sort_unstable();
    samples.sort_unstable_by_key(|p| (p.wait + p.critical, p.wait, p.draw));
    // Pair order statistics, never subtract marginal percentiles of
    // individual children. Keep a bounded schedule indexed by random rank.
    let mut points = Vec::with_capacity(samples.len());
    for (draw, x) in draws.into_iter().zip(samples.iter()) {
        let parent = target.sample(draw);
        let nonlocal = x.wait + x.critical;
        if parent < nonlocal {
            return Err(format!(
                "required path {}ms plus admission {}ms exceeds paired observation {parent}ms. Check ordering, window, boundary and correlation",
                x.critical, x.wait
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
    // Never charge a rank less than its fitted prerequisite cost. Testing
    // the left endpoint suffices because the input quantile is monotone.
    if target.sample(0) < points[0].wait + points[0].critical {
        return Err("minimum latency falls below the observed required path. Supply a measured p0 and check ordering".into());
    }
    points[0].from = 0;
    points.dedup_by_key(|p| p.from);
    let n = points.len().min(MAX_BINS);
    rule.bins = (0..n).map(|i| points[i * points.len() / n]).collect();
    Ok(())
}

fn verify(
    m: &Model,
    i: usize,
    rule: &Rule,
    row: &Observations,
    fallback: Curve,
) -> Result<Check, String> {
    let measured = m.routes[i].measurement.as_ref().unwrap();
    let target = rule.profile.as_ref().unwrap();
    if row.failed > 0 {
        return Err(format!(
            "{} failed or censored baseline observations alongside {} successes. Check timeouts and baseline load",
            row.failed, row.count
        ));
    }
    let n = row.samples.len();
    if n == 0 {
        return Err("no baseline observations".into());
    }
    let mut seen: Vec<_> = row.samples.iter().map(|x| x.duration).collect();
    let mut wanted: Vec<_> = row.samples.iter().map(|x| target.sample(x.draw)).collect();
    seen.sort_unstable();
    wanted.sort_unstable();
    if rule.queue_work.is_some() {
        // This hypothesis predicts queue positions, not a random draw for
        // each arrival. Require the exact histogram in the probe, including
        // every discrete jump, with neither smoothing nor a tolerance.
        let mut start = 0;
        for (rank, ms) in measured.anchors() {
            let end = (n as u64 * rank).div_ceil(1_000_000) as usize;
            wanted[start..end].fill(ms);
            start = end;
        }
    }
    let error = seen
        .iter()
        .zip(&wanted)
        .map(|(a, b)| a.abs_diff(*b))
        .max()
        .unwrap();
    // An exact fixed duration or histogram cannot be softened by a tolerance.
    let tolerance = u64::from(!measured.is_empirical());
    if error > tolerance {
        return Err(format!(
            "baseline replay differs from matched latency draws by up to {error}ms (allowed {tolerance}ms)"
        ));
    }
    let mut anchors = vec![];
    for (rank, ms) in measured.anchors() {
        let index = (n as u64 * rank).div_ceil(1_000_000) as usize - 1;
        if rank < 1_000_000 && (n as u64) * (1_000_000 - rank).min(rank) < 1_000_000 {
            return Err(format!(
                "{n} samples cannot resolve rank {rank}ppm. Supply a longer baseline"
            ));
        }
        // A finite seed can have a different count on each side of a
        // discrete jump. Check rank within a three-standard-error band.
        let p = rank as f64 / 1e6;
        let width = (3.0 * (n as f64 * p * (1.0 - p)).sqrt()).ceil() as usize;
        let below = seen.partition_point(|v| v.saturating_add(tolerance) < ms);
        let through = seen.partition_point(|v| *v <= ms + tolerance);
        if (rank < 1_000_000 && below > index + width) || through + width <= index {
            return Err(format!(
                "rank {rank}ppm expects {ms}ms, replay has {}ms from {n} observations",
                seen[index]
            ));
        }
        anchors.push((rank, ms, seen[index]));
    }
    Ok(Check {
        boundary: measured.boundary,
        curve: (!measured.is_empirical()).then_some(measured.interpolation.unwrap_or(fallback)),
        observations: row.count,
        retained: n,
        censored: row.censored,
        timeout_ms: rule.timeout_ms,
        timeout_bounds_ppm: measured.timeout_bounds(rule.timeout_ms),
        required_floor_ms: rule.floor_ms,
        max_paired_error_ms: error,
        queue_work_ms: rule.queue_work,
        anchors,
    })
}

pub(super) fn calibrate(
    m: &Model,
    baseline: &Scenario,
    rules: &Rules,
    mut fit: Fit,
    tick: &impl Fn(u64) -> Result<(), String>,
) -> Result<Result<Candidate, String>, String> {
    let mut s = baseline.clone();
    s.events.clear();
    let depth = depths(&s);
    let mut passes = 0;
    let levels: BTreeSet<_> = depth
        .iter()
        .enumerate()
        .filter(|(i, _)| fit.rules[*i].is_some())
        .map(|(_, d)| *d)
        .collect();
    s.timing = Some(fit);
    let mut run = |s: &Scenario| -> Result<Probe, String> {
        passes += 1;
        let mut probe = Probe::new(m);
        world::profile(m, s, rules, &mut probe, tick)?;
        Ok(probe)
    };
    // Provisional values at higher levels must not consume resources or
    // obscure a slow dependency. Each level observes the real scheduler.
    for rule in s.timing.as_mut().unwrap().rules.iter_mut().flatten() {
        rule.pending = true;
    }
    for level in levels {
        let mut probe = run(&s)?;
        let current = s.timing.as_mut().unwrap();
        for (i, rule) in current.rules.iter_mut().enumerate() {
            if depth[i] != level {
                continue;
            }
            if let Some(rule) = rule
                && let Err(e) = adjust(
                    rule,
                    &mut probe.rows[i],
                    m.routes[i].measurement.as_ref().unwrap(),
                    current.curve,
                )
            {
                return Ok(Err(format!("{}: {e}", m.routes[i].name)));
            }
        }
    }
    // Shared contention can change after fitting the next level. Refit
    // against observed waits, with a hard stop for unstable feedback.
    for iteration in 0..=3 {
        let mut probe = run(&s)?;
        let current = s.timing.as_mut().unwrap();
        let mut checks = BTreeMap::new();
        let mut reasons = vec![];
        for (i, rule) in current.rules.iter_mut().enumerate() {
            let Some(rule) = rule else {
                continue;
            };
            match verify(m, i, rule, &probe.rows[i], current.curve) {
                Ok(check) => {
                    checks.insert(m.routes[i].name.clone(), check);
                }
                Err(e) => {
                    let name = &m.routes[i].name;
                    let measured = m.routes[i].measurement.as_ref().unwrap();
                    if iteration == 0
                        && measured.is_empirical()
                        && measured.boundary == Boundary::Server
                        && s.calls[i].is_empty()
                        && probe.rows[i].samples.iter().any(|p| p.wait > 0)
                    {
                        // Can the worker queue itself account for the longer
                        // durations, with constant service at the minimum?
                        rule.queue_work = Some(rule.profile.as_ref().unwrap().min());
                        reasons.push(e);
                        continue;
                    }
                    if iteration == 3 || probe.rows[i].failed != 0 {
                        return Ok(Err(format!("{name}: {e}")));
                    }
                    if let Err(why) = adjust(
                        rule,
                        &mut probe.rows[i],
                        m.routes[i].measurement.as_ref().unwrap(),
                        current.curve,
                    ) {
                        return Ok(Err(format!("{name}: {why}")));
                    }
                    reasons.push(e);
                }
            }
        }
        if reasons.is_empty() {
            fit = s.timing.take().unwrap();
            return Ok(Ok(Candidate {
                fit,
                checks,
                passes,
            }));
        }
    }
    unreachable!()
}
