//! Plan a bounded set of fixed deployments before running any simulations.
use crate::{input, invariant};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub(crate) mod capacity;
pub(crate) mod grid;
mod render;
pub use render::render;

type Counts = BTreeMap<String, usize>;

#[derive(Clone, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Options {
    pub vary: Vec<String>,
    pub replicas: Vec<String>,
    pub strategy: String,
    pub budget: usize,
    pub seed: u64,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            vary: vec![],
            replicas: vec![],
            strategy: "exhaustive".into(),
            budget: 1000,
            seed: 0,
        }
    }
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
enum Strategy {
    Exhaustive,
    Boundary,
    Sampled,
}

pub struct Plan {
    grid: grid::Grid,
    model: input::Model,
    worst_case_capacity: BTreeMap<String, capacity::Capacity>,
    worst_case_configuration: BTreeMap<String, invariant::Findings>,
    axes: Vec<grid::Axis>,
    options: Options,
    strategy: Strategy,
    total: u64,
    planned: u64,
}

pub(crate) fn lower_corner(scene: &str) -> Result<String, String> {
    let grid = grid::Grid::read(scene, &[])?;
    grid.concrete(&grid.corner(false))
}

pub fn resolve(scene: &str, replicas: &[String]) -> Result<String, String> {
    let grid = grid::Grid::read(scene, replicas)?;
    grid.concrete(&grid.selected)
}

pub fn plan(
    scene: &str,
    scenarios: &str,
    options: &Options,
    scenario: Option<&str>,
) -> Result<Plan, String> {
    if !(1..=10_000).contains(&options.budget) {
        return Err("budget must be in 1..=10000".into());
    }
    let strategy = match options.strategy.as_str() {
        "exhaustive" => Strategy::Exhaustive,
        "boundary" => Strategy::Boundary,
        "sampled" => Strategy::Sampled,
        _ => return Err("strategy must be exhaustive, boundary or sampled".into()),
    };
    let grid = grid::Grid::read(scene, &options.replicas)?;
    let axes = grid.dimensions(&options.vary)?;
    let total = grid::cardinality(&axes, false)?;
    let planned = match strategy {
        Strategy::Exhaustive => total,
        Strategy::Boundary => grid::cardinality(&axes, true)?,
        Strategy::Sampled => total.min(options.budget as u64),
    };
    let model = grid.models(scenarios)?;
    let capacity = capacity::capacity(&model, &grid.corner(true), &grid.corner(false), None);
    let mut worst_case_configuration = BTreeMap::new();
    let mut keys = 0;
    for s in &model.scenarios {
        if scenario.is_none_or(|name| s.name == name) {
            let findings = invariant::configuration_checks(&model, s, &capacity)?;
            keys = findings.check_limit(keys)?;
            worst_case_configuration.insert(s.name.clone(), findings);
        }
    }
    Ok(Plan {
        worst_case_capacity: capacity,
        worst_case_configuration,
        grid,
        model,
        axes,
        options: options.clone(),
        strategy,
        total,
        planned,
    })
}

impl Plan {
    pub fn validation_scene(&self) -> Result<String, String> {
        self.grid.concrete(&self.grid.corner(false))
    }

    pub fn planned(&self) -> u64 {
        self.planned
    }

    pub fn summary(&self) -> Value {
        json!({
            "strategy":self.strategy,
            "seed":self.options.seed,
            "total_configurations":self.total,
            "planned":self.planned(),
            "ready":self.planned<=self.options.budget as u64,
            "budget":self.options.budget,
            "dimensions":self.axes,
            "pinned":self.grid.selected,
            "worst_case_configuration":self.worst_case_configuration,
            "capacity":self.capacity_summary()
        })
    }

    pub fn explore<F>(&self, mut run: F) -> Result<Value, String>
    where
        F: FnMut(usize, &Counts, &str) -> Result<Value, String>,
    {
        if self.planned > self.options.budget as u64 {
            return Err(format!(
                "{} configurations exceed budget {}. Pin ranges, choose --strategy sampled, or raise --budget",
                self.planned, self.options.budget
            ));
        }
        let ranks: Vec<u64> = match self.strategy {
            Strategy::Sampled => grid::sample(self.total, &self.options)
                .into_iter()
                .collect(),
            _ => (0..self.planned).collect(),
        };
        let mut result = self.summary();
        let mut configurations = Vec::with_capacity(ranks.len());
        let (mut failed, mut passed, mut incomplete) = (0u64, 0u64, 0u64);
        let mut bytes = 0;
        for (index, rank) in ranks.into_iter().enumerate() {
            let counts = grid::decode_rank(rank, &self.axes, &self.grid.selected, self.strategy);
            let scene = self.grid.concrete(&counts)?;
            let response = run(index, &counts, &scene)?;
            let reports = response.as_array().map(Vec::as_slice);
            let status = if response.get("error").is_some() {
                "incomplete"
            } else {
                classify(reports.ok_or("expected an array of scenario reports")?)?
            };
            match status {
                "passed" => passed += 1,
                "failed" => failed += 1,
                _ => incomplete += 1,
            }
            let mut row = json!({
                "index":index,
                "replicas":counts,
                "status":status,
                "capacity":self.point_capacity(&counts,reports)
            });
            if reports.is_some() {
                row["reports"] = response;
            } else {
                row["error"] = response["error"].clone();
            }
            // A configuration count alone cannot bound the report size when
            // there are thousands of services and hundreds of scenarios.
            bytes += serde_json::to_vec(&row).map_err(|e| e.to_string())?.len();
            if bytes > 64 * 1024 * 1024 {
                return Err(
                    "exploration output exceeds 64 MiB. Reduce --budget or pin ranges".into(),
                );
            }
            configurations.push(row);
        }
        let unexplored = self.total - self.planned;
        let status = if failed > 0 {
            "failed"
        } else if incomplete > 0 || unexplored > 0 {
            "incomplete"
        } else {
            "passed"
        };
        result["status"] = json!(status);
        result["executed"] = json!(configurations.len());
        result["passed"] = json!(passed);
        result["failed"] = json!(failed);
        result["incomplete"] = json!(incomplete);
        result["unexplored"] = json!(unexplored);
        result["coverage_percent"] = json!(100.0 * self.planned as f64 / self.total as f64);
        result["configurations"] = Value::Array(configurations);
        Ok(result)
    }
}

fn classify(reports: &[Value]) -> Result<&'static str, String> {
    let mut missing = reports.is_empty();
    for report in reports {
        let violations = report["violations"]
            .as_object()
            .ok_or("report missing violations")?;
        if !violations.is_empty() {
            return Ok("failed");
        }
        missing |= !report["insufficient"]
            .as_array()
            .ok_or("report missing insufficient checks")?
            .is_empty();
    }
    Ok(if missing { "incomplete" } else { "passed" })
}
