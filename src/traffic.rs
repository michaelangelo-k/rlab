//! Open workloads. Each cursor carries the unspent intensity of one stream.
//! Each stream holds one future arrival or the next rate-window scan.
//! Sparse streams yield to the scheduler so cancellation stays responsive.
use crate::{
    input::{MS, Model, SECOND, Scenario, Stream, timing::log2},
    world::rate_draw,
};
use serde::{Deserialize, Serialize};
use std::{cmp::Reverse, collections::BinaryHeap};

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Pattern {
    #[default]
    Steady,
    Random,
    Bursty,
}
impl Pattern {
    pub const ALL: [Self; 3] = [Self::Steady, Self::Random, Self::Bursty];
}

#[derive(Default, Serialize, Deserialize)]
struct Cursor {
    actor: usize,
    ordinal: u64,
    window: u64,
    intensity: u128,
    rate: Option<u64>,
}
#[derive(Default, Serialize, Deserialize)]
pub struct Arrivals {
    cursors: Vec<Cursor>,
    scans: u64,
    pending: BinaryHeap<Reverse<(u64, usize)>>,
    next_free: Vec<u64>,
    // Adjusted time, raw time, identity-based tie rank, stream index.
    heap: BinaryHeap<Reverse<(u64, u64, u64, usize)>>,
}
fn draw(s: &Scenario, w: &Stream, n: u64, purpose: u64) -> u64 {
    rate_draw(rate_draw(purpose, w.key, s.seed), w.key, n)
}
fn interval(s: &Scenario, w: &Stream, n: u64) -> u64 {
    match s.pattern {
        Pattern::Random => {
            // log2 in Q57. Draw strictly inside (0,1), convert -ln(U) to
            // picosecond × requests/second using a Q32 approximation of ln 2.
            let u = 1 + (draw(s, w, n, 0xa2c7) >> 2);
            let log = (62u64 << 57) - log2(u);
            let q = (u128::from(log) * 2_977_044_472) >> 32;
            1 + ((q * SECOND as u128) >> 57) as u64
        }
        _ if n > 0 => SECOND,
        Pattern::Steady if s.seed == 0 => 0,
        _ => ((draw(s, w, 0, 0x561f) as u128 * SECOND as u128) >> 64) as u64,
    }
}
/// Compress each period onto half its duration. A targeted probe uses two
/// short active intervals whose starts are separated by a retry or expiry.
fn burst(s: &Scenario, w: &Stream, t: u64, from: u64, end: u64) -> u64 {
    let period = match s.burst_gap_ps {
        Some(gap) => gap.saturating_mul(2).max(100 * MS),
        None if s.seed & 1 == 0 => 10 * MS,
        None => 100 * MS,
    };
    let base = from + ((t - from) / period) * period;
    let width = (end - base).min(period);
    let offset = t - base;
    if let Some(gap) = s.burst_gap_ps.filter(|g| *g > 0 && *g < width) {
        let half = width.div_ceil(2);
        let active = (width - gap).min(gap).min(half).div_ceil(8);
        let local = offset % half;
        return base
            + if offset >= half { gap } else { 0 }
            + (local as u128 * active as u128 / half as u128) as u64;
    }
    let phase = match s.seed % 4 {
        0 | 1 => 0,
        _ => ((draw(s, w, 0, 0x886e) as u128 * (width / 2) as u128) >> 64) as u64,
    };
    base + phase + offset / 2
}
// A new window can contain no arrival even with a nonzero sampled rate.
// Limit lookahead per cursor and charge each rate sample exactly once.
const WINDOW_BATCH: usize = 64;
enum Step {
    Arrival(u64),
    Resume(u64),
}
impl Cursor {
    fn next(&mut self, s: &Scenario, w: &Stream, scans: &mut u64) -> Option<Step> {
        let width = if w.rps.is_fixed() {
            w.end_ps - w.start_ps
        } else {
            w.window_ps
        };
        let mut from = w.start_ps + self.window * width;
        for _ in 0..WINDOW_BATCH {
            let end = (from + width).min(w.end_ps);
            let rate = *self.rate.get_or_insert_with(|| {
                *scans += 1;
                w.rps.sample(rate_draw(s.seed, w.key, self.window))
            });
            let amount = (end - from) as u128 * rate as u128;
            if self.intensity < amount {
                let t = from + (self.intensity / rate as u128) as u64;
                return Some(Step::Arrival(if s.pattern == Pattern::Bursty {
                    burst(s, w, t, from, end)
                } else {
                    t
                }));
            }
            if end == w.end_ps {
                return None;
            }
            self.window += 1;
            self.intensity -= amount;
            self.rate = None;
            from = end;
        }
        Some(Step::Resume(from))
    }
}

impl Arrivals {
    pub fn new(m: &Model, s: &Scenario) -> Self {
        let mut a = Self {
            next_free: vec![0; m.actors.len()],
            ..Default::default()
        };
        for (i, w) in s.workload.iter().enumerate() {
            a.cursors.push(Cursor {
                actor: m.routes[w.entry].actor,
                intensity: interval(s, w, 0) as u128,
                ..Default::default()
            });
            // Preserve all configured streams and stable stream addresses.
            // A partial fit suppresses arrivals only, never static checks.
            if s.timing.as_ref().is_some_and(|fit| !fit.covers(w.entry)) {
                continue;
            }
            if w.rps.is_fixed() {
                a.advance(s, i);
            } else {
                a.pending.push(Reverse((w.start_ps, i)));
            }
        }
        a
    }
    fn advance(&mut self, s: &Scenario, i: usize) {
        let w = &s.workload[i];
        let c = &mut self.cursors[i];
        match c.next(s, w, &mut self.scans) {
            Some(Step::Arrival(t)) => self.heap.push(Reverse((
                t.max(self.next_free[c.actor]),
                t,
                draw(s, w, c.ordinal, 0x2da4),
                i,
            ))),
            Some(Step::Resume(t)) => self.pending.push(Reverse((t, i))),
            None => (),
        }
    }
    pub fn scans(&self) -> u64 {
        self.scans
    }
    /// Earliest arrival or rate-window resumption.
    pub fn peek(&self) -> Option<u64> {
        let ready = self.heap.peek().map(|Reverse((t, ..))| *t);
        let pending = self.pending.peek().map(|Reverse((t, _))| *t);
        match (ready, pending) {
            (Some(a), Some(b)) => Some(a.min(b)),
            _ => ready.or(pending),
        }
    }
    /// Resolve every due cursor before tie-breaking. A visit with only
    /// rate-window work returns None without advancing any request ordinal.
    pub fn pop(&mut self, s: &Scenario) -> Result<Option<(usize, u64)>, String> {
        let Some(t) = self.peek() else {
            return Ok(None);
        };
        while let Some(&Reverse((at, i))) = self.pending.peek() {
            if at != t {
                break;
            }
            self.pending.pop();
            self.advance(s, i);
        }
        let Some(&Reverse((at, raw, _, i))) = self.heap.peek() else {
            return Ok(None);
        };
        if at != t {
            return Ok(None);
        }
        self.heap.pop();
        let c = &mut self.cursors[i];
        let w = &s.workload[i];
        let end = if w.rps.is_fixed() {
            w.end_ps
        } else {
            (w.start_ps + (c.window + 1) * w.window_ps).min(w.end_ps)
        };
        if t >= end || t < raw {
            return Err("generated collision exceeds the traffic interval".into());
        }
        let n = c.ordinal;
        c.ordinal += 1;
        c.intensity += interval(s, w, c.ordinal) as u128;
        self.next_free[c.actor] = t + 1;
        self.advance(s, i);
        // Repair only heads affected by this admission. A later unadjusted
        // tie becomes the minimum before it can ever be dispatched.
        while let Some(mut item) = self.heap.peek_mut() {
            let Reverse((at, _, _, stream)) = &mut *item;
            let min = self.next_free[self.cursors[*stream].actor];
            if *at >= min {
                break;
            }
            *at = min;
        }
        Ok(Some((i, n)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn workload(streams: &str) -> Model {
        crate::input::parse("actors:
 - {id: one, name: one, workers: 4, routes: [{id: get, endpoint_name: get, protocol: http1, latency_ms: {p89: 2}}]}
 - {id: two, name: two, workers: 4, routes: [{id: get, endpoint_name: get, protocol: http1, latency_ms: {p89: 2}}]}",
 &format!("scenarios:
 - name: arrivals
   duration: 1s
   workload: [{streams}]")).unwrap()
    }
    fn consume(mut a: Arrivals, s: &Scenario) -> Vec<(u64, &str, u64)> {
        let mut result = vec![];
        while let Some(t) = a.peek() {
            let Some((i, n)) = a.pop(s).unwrap() else {
                continue;
            };
            result.push((t, s.workload[i].id.as_str(), n));
        }
        result
    }
    #[test]
    fn ordering_and_checkpoints_preserve_every_start() {
        let a = "{id: a, journey: one.get, rps: 1000}";
        let b = "{id: b, journey: one.get, rps: 1000}";
        let c = "{id: c, journey: two.get, rps: 1000}";
        let mut m = workload(&format!("{a},{b},{c}"));
        let mut other = workload(&format!("{b},{a}"));
        for pattern in Pattern::ALL {
            m.scenarios[0].pattern = pattern;
            other.scenarios[0].pattern = pattern;
            let s = &m.scenarios[0];
            let mut cursor = Arrivals::new(&m, s);
            let starts = consume(Arrivals::new(&m, s), s);
            if pattern == Pattern::Steady {
                assert_eq!(starts.len(), 3000);
                assert_eq!([starts[0].0, starts[1].0, starts[2].0], [0, 0, 1]);
                assert_eq!(starts[2999].0, 999 * MS + 1);
            }
            for _ in 0..133 {
                cursor.pop(s).unwrap();
            }
            let restored = serde_json::from_slice(&serde_json::to_vec(&cursor).unwrap()).unwrap();
            assert_eq!(consume(restored, s), starts[133..]);
            let sub = &other.scenarios[0];
            assert_eq!(
                consume(Arrivals::new(&other, sub), sub),
                starts
                    .into_iter()
                    .filter(|x| x.1 != "c")
                    .collect::<Vec<_>>()
            );
        }
    }
    #[test]
    fn integrated_rate_retains_fractional_intervals_and_random_spacing() {
        let mut m = workload("{id: a, journey: one.get, rps: 10000}");
        for pattern in Pattern::ALL {
            m.scenarios[0].pattern = pattern;
            let s = &m.scenarios[0];
            let events = consume(Arrivals::new(&m, s), s);
            assert!(events.windows(2).all(|p| p[1].0 > p[0].0));
            assert!(events.last().unwrap().0 < SECOND);
            let close = events
                .windows(2)
                .filter(|p| p[1].0 - p[0].0 < MS / 10)
                .count();
            match pattern {
                Pattern::Steady => assert_eq!(close, 0),
                Pattern::Bursty => {
                    assert_eq!(events.len(), 10000);
                    assert!(close > 9500);
                }
                Pattern::Random => {
                    assert!((9500..10500).contains(&events.len()));
                    assert!((5700..6900).contains(&close));
                }
            }
        }
        let m = workload("{id: a, journey: one.get, rps: 3}");
        let s = &m.scenarios[0];
        assert_eq!(
            consume(Arrivals::new(&m, s), s),
            [(0, "a", 0), (SECOND / 3, "a", 1), (2 * SECOND / 3, "a", 2)]
        );
    }

    #[test]
    fn yielding_sparse_windows_preserves_fractional_intensity_and_replay() {
        let m = workload(
            "{id: a, journey: one.get, rps: {window: 100us, points: [{percentile: p50, value: 0}, {percentile: p100, value: 17}]}}",
        );
        let s = &m.scenarios[0];
        let w = &s.workload[0];
        // Integrate all ten thousand windows independently. A steady request
        // belongs at each whole-request crossing, starting at rank zero.
        let mut area = 0;
        let mut expected = vec![];
        for i in 0..10_000 {
            let rate = w.rps.sample(rate_draw(s.seed, w.key, i));
            let amount = rate * w.window_ps;
            let threshold = expected.len() as u64 * SECOND;
            if area + amount > threshold {
                let t = i * w.window_ps + (threshold - area) / rate;
                expected.push((t, "a", expected.len() as u64));
            }
            area += amount;
        }
        assert!(expected.len() > 1);
        let mut starts = vec![];
        let mut cursor = Arrivals::new(&m, s);
        let mut restored = false;
        while let Some(t) = cursor.peek() {
            if let Some((_, n)) = cursor.pop(s).unwrap() {
                starts.push((t, "a", n));
            } else if !restored && !starts.is_empty() {
                cursor = serde_json::from_slice(&serde_json::to_vec(&cursor).unwrap()).unwrap();
                restored = true;
            }
        }
        assert!(restored);
        assert_eq!(starts, expected);
        assert_eq!(cursor.scans(), 10_000);
    }
}
