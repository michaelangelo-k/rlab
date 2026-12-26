//! Static arithmetic over configured pool limits. No traffic assumption.
use super::{Counts, Plan};
use crate::input::{Actor, Model};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[derive(Serialize, Deserialize)]
struct Pool {
    replicas: u64,
    min_size: u64,
    size: u64,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Capacity {
    clients: BTreeMap<String, Pool>,
    replicas: u64,
    session_limit: u64,
    per_replica_limit: u64,
    minimum_sessions: u64,
    pool_ceiling: u64,
    headroom: i64,
    configured_overcommit: bool,
    unsatisfiable_minimums: bool,
    single_replica_overcommit_possible: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    refusals: Option<u64>,
}

impl Capacity {
    pub(crate) fn violation(&self) -> Option<String> {
        if !self.configured_overcommit {
            return None;
        }
        let (amount, label) = if self.unsatisfiable_minimums {
            (self.minimum_sessions, "Pool minimums cannot fit")
        } else {
            (self.pool_ceiling, "Full pools would exceed capacity")
        };
        // Include all operands in the structured output. Bound the text in
        // case thousands of clients share one database.
        let mut remainder = amount;
        let mut terms = self
            .clients
            .iter()
            .take(6)
            .map(|(name, pool)| {
                let size = if self.unsatisfiable_minimums {
                    pool.min_size
                } else {
                    pool.size
                };
                remainder -= pool.replicas * size;
                format!("{name} {} x {size}", pool.replicas)
            })
            .collect::<Vec<_>>()
            .join(" + ");
        if self.clients.len() > 6 {
            terms.push_str(&format!(
                " + {remainder} from {} more clients",
                self.clients.len() - 6
            ));
        }
        Some(format!(
            "{label}. {terms} = {amount} sessions. {} x {} = {} available. Excess {}.",
            self.replicas,
            self.per_replica_limit,
            self.session_limit,
            amount - self.session_limit
        ))
    }
}

fn count(actor: &Actor, counts: &Counts) -> u64 {
    counts.get(&actor.name).copied().unwrap_or(actor.replicas) as u64
}

pub(crate) fn capacity(
    model: &Model,
    clients: &Counts,
    servers: &Counts,
    reports: Option<&[Value]>,
) -> BTreeMap<String, Capacity> {
    let mut result = BTreeMap::new();
    for db in &model.actors {
        let Some(limit) = db.max_connections() else {
            continue;
        };
        let per_replica_limit = limit as u64;
        result.insert(
            db.name.clone(),
            Capacity {
                clients: BTreeMap::new(),
                replicas: count(db, servers),
                session_limit: per_replica_limit * count(db, servers),
                per_replica_limit,
                minimum_sessions: 0,
                pool_ceiling: 0,
                headroom: 0,
                configured_overcommit: false,
                unsatisfiable_minimums: false,
                single_replica_overcommit_possible: false,
                refusals: reports.map(|_| 0),
            },
        );
    }
    for actor in &model.actors {
        for conn in &actor.connections {
            if let Some(db) = result.get_mut(model.actors[conn.target].name.as_str()) {
                let pool = Pool {
                    replicas: count(actor, clients),
                    min_size: conn.pool.min_size as u64,
                    size: conn.pool.size as u64,
                };
                db.minimum_sessions += pool.replicas * pool.min_size;
                db.pool_ceiling += pool.replicas * pool.size;
                db.clients.insert(actor.name.clone(), pool);
            }
        }
    }
    for db in result.values_mut() {
        // At most 100,000 pools or replicas with 1,000,000 seats each.
        db.headroom = db.session_limit as i64 - db.pool_ceiling as i64;
        db.configured_overcommit = db.headroom < 0;
        db.unsatisfiable_minimums = db.minimum_sessions > db.session_limit;
        db.single_replica_overcommit_possible = db.pool_ceiling > db.per_replica_limit;
    }
    // Count each rejected database attempt at the database only. Upstream
    // fallout is separately visible in the ordinary per-route reports.
    for report in reports.unwrap_or_default() {
        for route in &model.routes {
            if let Some(db) = result.get_mut(model.actors[route.actor].name.as_str()) {
                let n = report["routes"][&route.name]["reasons"]["connection_limit"]
                    .as_u64()
                    .unwrap_or_default();
                *db.refusals.get_or_insert(0) += n;
            }
        }
    }
    result
}

impl Plan {
    pub(super) fn capacity_summary(&self) -> Value {
        let low = self.grid.corner(false);
        let high = self.grid.corner(true);
        let min = capacity(&self.model, &low, &low, None);
        let max = capacity(&self.model, &high, &high, None);
        let worst = &self.worst_case_capacity;
        let mut result = json!({});
        for (db, at_min) in min {
            result[&db] = json!({"at_min":at_min,"at_max":max[&db],"worst_case":worst[&db]});
        }
        result
    }

    pub(super) fn point_capacity(&self, counts: &Counts, reports: Option<&[Value]>) -> Value {
        json!(capacity(&self.model, counts, counts, reports))
    }
}
