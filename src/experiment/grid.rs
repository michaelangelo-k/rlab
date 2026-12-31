//! A point in a deployment grid is a concrete scene. The simulation kernel
//! never has to interpret an interval or decide when to change deployment size.
use super::{Counts, Options, Strategy};
use crate::input;
use serde::{Deserialize, Serialize};
use serde_yaml_ng::Value;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Range {
    pub min: usize,
    pub max: usize,
}

#[derive(Serialize)]
pub(super) struct Axis {
    pub name: String,
    #[serde(flatten)]
    pub range: Range,
}

pub(crate) struct Grid {
    scene: Value,
    original: String,
    axes: BTreeMap<String, (usize, Range)>,
    pub(super) selected: Counts,
}

impl Grid {
    pub fn read(scene: &str, selections: &[String]) -> Result<Self, String> {
        // Decode before substitution so duplicate keys, tags and nulls fail
        // exactly as they do for a scalar scene.
        let original = scene.to_string();
        let mut scene: Value = input::decode(scene).map_err(|e| format!("scene: {e}"))?;
        let mut axes = BTreeMap::new();
        let actors = scene["actors"]
            .as_sequence()
            .ok_or("scene.actors must be a list")?;
        let mut seen = BTreeMap::new();
        for (i, item) in actors.iter().enumerate() {
            let name = item["name"]
                .as_str()
                .ok_or_else(|| format!("scene.actors[{i}].name is required"))?;
            if let Some(first) = seen.insert(name, i) {
                return Err(format!(
                    "duplicate actor {name} at actors[{first}] and actors[{i}]"
                ));
            }
            if let Some(raw) = item.get("replicas").filter(|r| r.is_mapping()) {
                let range: Range = serde_yaml_ng::from_value(raw.clone())
                    .map_err(|e| format!("{name}.replicas: {e}"))?;
                if range.min == 0 || range.min > range.max || range.max > 100_000 {
                    return Err(format!(
                        "{name}.replicas requires 1 <= min <= max <= 100000"
                    ));
                }
                axes.insert(name.to_string(), (i, range));
            }
        }
        if !axes.is_empty() {
            input::decimals::preserve(&original, &mut scene)?;
        }
        let mut selected = Counts::new();
        for pair in selections {
            let (name, value) = pair
                .split_once('=')
                .ok_or("expected --replicas name=count")?;
            let count = value
                .parse::<usize>()
                .map_err(|_| format!("invalid replica count {value}"))?;
            let (_, range) = axes
                .get(name)
                .ok_or_else(|| format!("{name} has no replica range"))?;
            if !(range.min..=range.max).contains(&count) {
                return Err(format!("{name} must be in {}..={}", range.min, range.max));
            }
            if selected.insert(name.to_string(), count).is_some() {
                return Err(format!("duplicate --replicas for {name}"));
            }
        }
        Ok(Self {
            original,
            scene,
            axes,
            selected,
        })
    }

    pub fn range(&self, name: &str) -> Option<Range> {
        self.axes.get(name).map(|(_, r)| *r)
    }

    pub fn corner(&self, high: bool) -> Counts {
        self.axes
            .iter()
            .map(|(name, (_, range))| {
                let n = self.selected.get(name).copied().unwrap_or(if high {
                    range.max
                } else {
                    range.min
                });
                (name.clone(), n)
            })
            .collect()
    }

    pub fn concrete(&self, counts: &Counts) -> Result<String, String> {
        if self.axes.is_empty() {
            return Ok(self.original.clone());
        }
        let mut scene = self.scene.clone();
        for (name, (index, range)) in &self.axes {
            let n = match counts.get(name) {
                Some(n) => *n,
                None if range.min == range.max => range.min,
                None => {
                    return Err(format!(
                        "select --replicas {name}=N ({}..={}) or use explore",
                        range.min, range.max
                    ));
                }
            };
            scene["actors"][*index]["replicas"] = Value::from(n);
        }
        serde_json::to_string(&scene).map_err(|e| e.to_string())
    }

    pub fn models(&self, scenarios: &str) -> Result<input::Model, String> {
        let low = self.corner(false);
        let high = self.corner(true);
        // Replica-sensitive constraints are monotone. The lower corner catches
        // impossible outage events. The upper corner checks resource ceilings.
        let model = input::parse(&self.concrete(&low)?, scenarios)?;
        if low != high {
            input::parse(&self.concrete(&high)?, scenarios)?;
        }
        Ok(model)
    }

    pub(super) fn dimensions(&self, vary: &[String]) -> Result<Vec<Axis>, String> {
        let mut free: BTreeMap<_, _> = self
            .axes
            .iter()
            .filter(|(k, _)| !self.selected.contains_key(*k))
            .map(|(k, (_, r))| (k.clone(), *r))
            .collect();
        if vary.is_empty() {
            let mut axes: Vec<_> = free
                .into_iter()
                .map(|(name, range)| Axis { name, range })
                .collect();
            // Renaming a label must not change the deployment at a sampled rank.
            axes.sort_by_key(|axis| self.scene["actors"][self.axes[&axis.name].0]["id"].as_str());
            return Ok(axes);
        }
        let mut axes = Vec::new();
        for key in vary {
            let name = key
                .strip_suffix(".replicas")
                .ok_or("expected --vary name.replicas")?;
            let range = free
                .remove(name)
                .ok_or_else(|| format!("{key} must name a distinct, unselected replica range"))?;
            axes.push(Axis {
                name: name.to_string(),
                range,
            });
        }
        if let Some((name, _)) = free.first_key_value() {
            return Err(format!(
                "select --vary {name}.replicas or --replicas {name}=N"
            ));
        }
        Ok(axes)
    }
}

impl Axis {
    pub(super) fn width(&self, corners: bool) -> u64 {
        let n = (self.range.max - self.range.min + 1) as u64;
        if corners { n.min(2) } else { n }
    }
    pub(super) fn value(&self, digit: u64, corners: bool) -> usize {
        if corners && digit == 1 {
            self.range.max
        } else {
            self.range.min + digit as usize
        }
    }
}

pub(super) fn cardinality(axes: &[Axis], corners: bool) -> Result<u64, String> {
    axes.iter()
        .try_fold(1u64, |acc, a| acc.checked_mul(a.width(corners)))
        .ok_or_else(|| {
            "configuration count exceeds u64, pin dimensions with --replicas".to_string()
        })
}

pub(super) fn decode_rank(
    mut rank: u64,
    axes: &[Axis],
    pinned: &Counts,
    strategy: Strategy,
) -> Counts {
    let mut counts = pinned.clone();
    let corners = matches!(strategy, Strategy::Boundary);
    for axis in axes.iter().rev() {
        let base = axis.width(corners);
        counts.insert(axis.name.clone(), axis.value(rank % base, corners));
        rank /= base;
    }
    counts
}

// Floyd's subset algorithm uses O(budget) space even for a sparse sample
// from billions of configurations. SplitMix64 is private to grid selection.
pub(super) fn sample(total: u64, options: &Options) -> BTreeSet<u64> {
    let mut state = 0_u64;
    let mut selected = BTreeSet::new();
    for j in total.saturating_sub(options.budget as u64)..total {
        let n = j + 1;
        let pick = loop {
            state = state.wrapping_add(0x9e3779b97f4a7c15);
            let mut z = state;
            z = (z ^ (z >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94d049bb133111eb);
            z ^= z >> 31;
            // Keep a multiple of n outcomes to avoid modulo bias.
            if z >= n.wrapping_neg() % n {
                break z % n;
            }
        };
        if !selected.insert(pick) {
            selected.insert(j);
        }
    }
    selected
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn default_axis_order_survives_actor_rename_and_respects_explicit_vary() {
        let scene = r#"
actors:
  - {id: storage, name: a, replicas: {min: 1, max: 4}}
  - {id: api, name: b, replicas: {min: 2, max: 6}}
"#;
        for label in ["a", "z"] {
            let grid =
                Grid::read(&scene.replace("name: a", &format!("name: {label}")), &[]).unwrap();
            let default = grid.dimensions(&[]).unwrap();
            let points = decode_rank(1, &default, &Counts::new(), Strategy::Sampled);
            assert_eq!((points["b"], points[label]), (2, 2));
            let explicit = grid
                .dimensions(&[format!("{label}.replicas"), "b.replicas".into()])
                .unwrap();
            assert_eq!(explicit[0].name, label);
        }
    }

    #[test]
    fn small_products_cover_every_integer_tuple_once_and_all_corners() {
        for a in 1..=4 {
            for b in 1..=4 {
                for c in 1..=4 {
                    let axes = [("a", a), ("b", b), ("c", c)].map(|(name, n)| Axis {
                        name: name.into(),
                        range: Range { min: 2, max: n + 1 },
                    });
                    let mut expected = BTreeSet::new();
                    for i in 2..=a + 1 {
                        for j in 2..=b + 1 {
                            for k in 2..=c + 1 {
                                expected.insert([i, j, k]);
                            }
                        }
                    }
                    for strategy in [Strategy::Exhaustive, Strategy::Boundary] {
                        let corners = matches!(strategy, Strategy::Boundary);
                        if corners {
                            expected.retain(|v| {
                                v.iter().zip([a, b, c]).all(|(&x, n)| x == 2 || x == n + 1)
                            });
                        }
                        let n = cardinality(&axes, corners).unwrap();
                        let actual: BTreeSet<_> = (0..n)
                            .map(|i| {
                                let m = decode_rank(i, &axes, &Counts::new(), strategy);
                                [m["a"], m["b"], m["c"]]
                            })
                            .collect();
                        assert_eq!(n as usize, actual.len());
                        assert_eq!(actual, expected);
                    }
                }
            }
        }
    }

    #[test]
    fn sampling_neither_enumerates_nor_repeats() {
        for total in [1, 2, 3, 7, 128, u64::MAX] {
            {
                for budget in [1, 2, 7, 64, 256] {
                    let opts = Options {
                        budget,
                        ..Options::default()
                    };
                    let ranks = sample(total, &opts);
                    assert_eq!(ranks.len() as u64, total.min(budget as u64));
                    assert!(ranks.iter().all(|&rank| rank < total));
                }
            }
        }
    }
}
