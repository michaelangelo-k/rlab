//! Every CLI run gets all three inputs. Keep the work on an axis constant
//! unless that axis deliberately changes the number of submitted operations.
use std::fmt::Write;

pub struct Case {
    pub name: String,
    pub scene: String,
    pub scenarios: String,
    pub rules: &'static str,
    pub duration_ms: u64,
    pub requests: u64,
    pub operations: u64,
    pub failed_requests: u64,
}

impl Case {
    fn new(name: String, ms: u64, rps: u64) -> Self {
        Self {
            name,
            scene: "actors:\n".into(),
            scenarios: format!(
                "scenarios:\n  - name: bench\n    duration: {ms}ms\n    seed: 42\n    workload:\n"
            ),
            rules: "invariants: []\n",
            duration_ms: ms,
            requests: rps * ms / 1000,
            operations: rps * ms / 1000,
            failed_requests: 0,
        }
    }

    fn service(&mut self, name: &str, replicas: u64) {
        writeln!(
            self.scene,
            "  - type: service
    name: {name}
    replicas: {replicas}
    workers: 4096
    routes: [{{endpoint_name: get, protocol: http1, local_work_ms: 2}}]"
        )
        .unwrap();
    }

    fn traffic(&mut self, name: &str, rps: u64) {
        writeln!(
            self.scenarios,
            "      - {{journey: {name}.get, rps: {rps}}}"
        )
        .unwrap();
    }
}

fn independent(name: String, n: u64, replicas: u64) -> Case {
    let mut c = Case::new(name, 5000, 50_000);
    for i in 0..n {
        let service = format!("worker{i}");
        c.service(&service, replicas);
        c.traffic(&service, 50_000 / n);
    }
    c
}

const POLICY: &str = "protocol: http1, timeout_ms: 100, pool: {size: 4096}";

/// Count the entry service as level one. Fanout repeats calls only at the first hop.
pub fn path(name: String, ms: u64, rps: u64, depth: u64, fanout: u64) -> Case {
    let mut c = Case::new(name, ms, rps);
    c.traffic("api", rps);
    c.service("api", 1);
    let mut caller = "api".to_owned();
    for level in 1..depth {
        let target = format!("data{level}");
        writeln!(
            c.scene,
            "    connections:\n      - {{target: {target}, {POLICY}}}"
        )
        .unwrap();
        c.service(&target, 1);
        let count = if level == 1 {
            c.scenarios.push_str("    journeys:\n");
            fanout
        } else {
            1
        };
        writeln!(
            c.scenarios,
            "      - entry: {caller}.get\n        calls: [{{target: {target}.get, count: {count}}}]"
        )
        .unwrap();
        caller = target;
    }
    c.operations += (depth - 1) * fanout * c.requests;
    c
}

/// Split traffic across groups. Each entry service calls nine distinct dependencies.
fn groups(n: u64) -> Case {
    let mut c = Case::new(format!("groups-{n}"), 10_000, 30_000);
    let mut calls = String::new();
    for group in 0..n {
        let entry = format!("gateway{group}");
        c.service(&entry, 6);
        c.traffic(&entry, 30_000 / n);
        c.scene.push_str("    connections:\n");
        writeln!(calls, "      - entry: {entry}.get\n        calls:").unwrap();
        for dest in 0..9 {
            writeln!(c.scene, "      - {{target: data{group}_{dest}, {POLICY}}}").unwrap();
            writeln!(calls, "          - target: data{group}_{dest}.get").unwrap();
        }
        for dest in 0..9 {
            c.service(&format!("data{group}_{dest}"), 6);
        }
    }
    c.scenarios.push_str("    journeys:\n");
    c.scenarios += &calls;
    c.operations *= 10;
    c
}

pub fn volume(seconds: u64) -> Case {
    let mut c = Case::new(format!("volume-{seconds}"), seconds * 1000, 10_000);
    c.scene = include_str!("../../tests/fixtures/volume/scene.yaml").into();
    c.scenarios = include_str!("../../tests/fixtures/volume/scenarios.yaml")
        .replace("duration: 60s", &format!("duration: {seconds}s"));
    c.rules = include_str!("../../tests/fixtures/volume/invariants.yaml");
    c.operations *= 16;
    c
}

pub fn core() -> Vec<Case> {
    let mut cases = vec![groups(10), groups(30)];
    for n in [5, 10, 50, 100, 500, 1000] {
        cases.push(independent(format!("services-{n}"), n, 1));
    }
    for n in [10, 100, 1000, 10_000] {
        cases.push(independent(format!("replicas-{n}"), 1, n));
    }
    for n in [100, 1000, 10_000, 100_000, 1_000_000] {
        cases.push(path(format!("rps-{n}"), 2000, n, 2, 1));
    }
    for n in [1, 4, 10, 50, 100] {
        cases.push(path(format!("fanout-{n}"), 2000, 10_000, 2, n));
    }
    for n in [1, 5, 10, 20, 50] {
        cases.push(path(format!("depth-{n}"), 2000, 10_000, n, 1));
    }
    for n in [1, 10, 100, 1000] {
        cases.push(path(format!("seconds-{n}"), n * 1000, 1000, 2, 1));
    }
    for n in [8, 128, 4096] {
        let mut c = path(format!("pool-{n}"), 5000, 20_000, 2, 1);
        c.scene = c.scene.replace("size: 4096", &format!("size: {n}"));
        // 20 requests per ms hold each lease for 2 ms. A pool of eight
        // therefore completes 4 requests per ms on average, dropping 16.
        c.failed_requests = if n == 8 { 80_000 } else { 0 };
        cases.push(c);
    }
    // In the partial outage only the 20 reusable sessions pinned to the
    // first replica fail. New opens select the available replica.
    for (name, event, failed) in [
        ("healthy", "", 0),
        ("partial", "unavailable_replicas: 1", 20),
        ("outage", "unavailable_replicas: 2", 40_000),
        ("retry", "unavailable_replicas: 2", 39_800),
        ("saturated", "workers: 8", 24_000),
    ] {
        let mut c = path(name.into(), 5000, 20_000, 2, 1);
        c.scene = c.scene.replace(
            "name: data1\n    replicas: 1",
            "name: data1\n    replicas: 2",
        );
        if !event.is_empty() {
            writeln!(
                c.scenarios,
                "    events:\n      - {{target: data1, at: 1s, duration: 2s, {event}}}"
            )
            .unwrap();
            c.failed_requests = failed;
        }
        if name == "retry" {
            c.scene = c.scene.replace(
                POLICY,
                &format!("{POLICY}, retry: {{max_attempts: 3, initial_delay_ms: 5}}"),
            );
            // 40k calls see the outage. Every one retries, then all but 5 ms
            // worth of retries land in the outage again.
            c.operations += 40_000 + 39_900;
        }
        cases.push(c);
    }
    cases.push(volume(60));
    cases
}
