//! A sufficient worker bound scoped to a concrete traffic pattern and run.
//! No route may dispatch to this actor. A caller timing out can only shorten
//! its worker hold. Test the sliding demand envelope at arrivals alone.
use super::*;
use std::collections::{BTreeMap, VecDeque};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Bound {
    actor_id: String,
    workers: usize,
    maximum_hold_ps: u64,
    maximum_arrivals: usize,
    guaranteed_free_workers: usize,
}

pub(super) fn bounds(
    m: &Model,
    s: &Scenario,
    requests: u64,
) -> Result<BTreeMap<String, Bound>, String> {
    // Limit this optional proof to affordable traffic. A missing proof
    // never suppresses a simulation or upgrades the scope of its result.
    let mut result = BTreeMap::new();
    if requests > 1_000_000 || requests == 0 {
        return Ok(result);
    }
    let Some(fit) = s.timing.as_ref() else {
        return Ok(result);
    };
    let mut eligible = vec![true; m.actors.len()];
    for event in &s.events {
        eligible[event.actor] = false
    }
    for calls in &s.calls {
        for call in calls {
            eligible[m.routes[call.target].actor] = false
        }
    }
    let mut holds = vec![0u64; m.actors.len()];
    let mut samples = 0;
    for w in &s.workload {
        samples += if w.rps.is_fixed() {
            1
        } else {
            (w.end_ps - w.start_ps).div_ceil(w.window_ps)
        };
        if samples > 1_000_000 {
            return Ok(result);
        }
        let i = m.routes[w.entry].actor;
        if m.actors[i].replicas != 1 || !s.calls[w.entry].is_empty() {
            eligible[i] = false;
        } else if let Some((cost, _)) = fit.fixed_ps(w.entry) {
            holds[i] = holds[i].max(cost);
        } else {
            eligible[i] = false;
        }
    }
    if !s.workload.iter().any(|w| eligible[m.routes[w.entry].actor]) {
        return Ok(result);
    }
    let mut active = vec![VecDeque::new(); m.actors.len()];
    let mut peaks = vec![0; m.actors.len()];
    let mut generator = crate::traffic::Arrivals::new(m, s);
    let mut count = 0;
    while let Some(t) = generator.peek() {
        let Some((stream, _)) = generator.pop(s)? else {
            continue;
        };
        count += 1;
        let i = m.routes[s.workload[stream].entry].actor;
        if !eligible[i] {
            continue;
        }
        let queue = &mut active[i];
        while queue.front().is_some_and(|&old| t - old >= holds[i]) {
            queue.pop_front();
        }
        queue.push_back(t);
        peaks[i] = peaks[i].max(queue.len());
        if peaks[i] > m.actors[i].workers {
            eligible[i] = false
        }
    }
    if count != requests {
        return Err("worker envelope and execution disagree on offered traffic".into());
    }
    for (i, a) in m.actors.iter().enumerate() {
        if eligible[i] && peaks[i] > 0 {
            result.insert(
                a.name.clone(),
                Bound {
                    actor_id: a.id.clone(),
                    workers: a.workers,
                    maximum_hold_ps: holds[i],
                    maximum_arrivals: peaks[i],
                    guaranteed_free_workers: a.workers - peaks[i],
                },
            );
        }
    }
    Ok(result)
}
