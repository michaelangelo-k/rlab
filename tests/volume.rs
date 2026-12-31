use std::process::Command;

#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "9.6 million operations, run with cargo test --release"
)]
fn four_downstream_routes_share_three_services_and_a_database() {
    let run = Command::new(env!("CARGO_BIN_EXE_rlab"))
        .current_dir("tests/fixtures/volume")
        .args([
            "run",
            "scene.yaml",
            "scenarios.yaml",
            "invariants.yaml",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        run.status.code() == Some(3),
        "{}\n{}",
        String::from_utf8_lossy(&run.stderr),
        String::from_utf8_lossy(&run.stdout)
    );
    let reports: Vec<serde_json::Value> = serde_json::from_slice(&run.stdout).unwrap();
    assert_eq!(reports.len(), 1);
    let report = &reports[0];
    assert_eq!(report["scenario"], "peak_traffic");
    assert_eq!(report["requests"], 600_000);
    assert_eq!(report["operations"], 9_600_000);
    assert!(report["violations"].as_object().unwrap().is_empty());
    // The sample floor is the entire expected steady volume. Random
    // arrivals can fall short even when every page succeeds.
    let study = &report["calibration"];
    assert_eq!(study["classification"], "insufficient_evidence");
    let runs = study["runs"].as_array().unwrap();
    assert_eq!(runs.len(), 24);
    let mut short = 0;
    for run in runs {
        let n = run["requests"].as_u64().unwrap();
        assert_eq!(run["failed_requests"], 0);
        if run["pattern"] != "random" {
            assert_eq!(n, 600_000);
        }
        let insufficient = run["insufficient"].as_array().unwrap();
        if n < 600_000 {
            short += 1;
            assert_eq!(insufficient.len(), 1);
            assert!(
                insufficient[0]
                    .as_str()
                    .unwrap()
                    .contains(&format!("{n} eligible samples"))
            );
        } else {
            assert!(insufficient.is_empty());
        }
    }
    assert!(short > 0);
    assert_eq!(
        study["unknown_runs"]["user.complete_all_pages A.homepage"],
        short
    );
    let routes = report["routes"].as_object().unwrap();
    assert_eq!(routes.len(), 8);
    // Each homepage invokes five other service routes. Four routes
    // each read the shared database twice. Only E reads the private one.
    for (name, calls_per_page) in [
        ("A.homepage", 1),
        ("B.get_profile", 1),
        ("B.get_preferences", 1),
        ("C.get_inventory", 1),
        ("D.get_pricing", 1),
        ("E.get_exchange_rate", 1),
        ("shared_db.read", 8),
        ("private_db.read", 2),
    ] {
        assert_eq!(routes[name]["attempts"], 600_000 * calls_per_page, "{name}");
        assert_eq!(routes[name]["failures"], 0, "{name}");
    }
}
