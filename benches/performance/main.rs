//! Measure the release entry point, including planning and evidence reduction.
#[path = "../../tests/support/star.rs"]
mod fixture;
use serde_json::{Value, json};
use std::{env, fs, process::Command, time::Instant};

fn main() {
    let args: Vec<_> = env::args().skip(1).filter(|a| a != "--bench").collect();
    let Some(bin) = args.first() else { return };
    let binary = fs::canonicalize(bin).unwrap();
    let case = args.get(1).map_or("smoke", String::as_str);
    let tmp = env::temp_dir().join(format!("rlab-measure-{}", std::process::id()));
    fs::create_dir(&tmp).unwrap();
    let mut cmd = Command::new(binary);
    cmd.arg("run");
    match case {
        "fanout" | "smoke" => {
            let (scene, traffic) =
                fixture::star(100, 8000, if case == "fanout" { 10000 } else { 10 });
            for (file, value) in [
                ("s", scene),
                ("w", traffic),
                ("i", json!({"invariants":[]})),
            ] {
                fs::write(tmp.join(file), value.to_string()).unwrap();
                cmd.arg(tmp.join(file));
            }
        }
        "volume" | "recording" => {
            cmd.current_dir(if case == "volume" {
                "tests/fixtures/volume"
            } else {
                "examples/timeout"
            });
            cmd.args(["scene.yaml", "scenarios.yaml", "invariants.yaml"]);
            if case == "recording" {
                cmd.arg("--record").arg(tmp.join("case.rlab")).args([
                    "--bucket",
                    "10ms",
                    "--checkpoint",
                    "20ms",
                ]);
            }
        }
        _ => panic!("Use smoke, recording, volume or fanout"),
    }
    let start = Instant::now();
    let out = cmd.arg("--json").output().unwrap();
    let elapsed = start.elapsed().as_secs_f64();
    fs::remove_dir_all(tmp).unwrap();
    let result: Value = serde_json::from_slice(&out.stdout).unwrap();
    let r = &result[0];
    assert!(
        out.status.code() == Some(if case == "volume" { 3 } else { 0 }),
        "{}",
        String::from_utf8_lossy(&out.stdout)
            .chars()
            .take(500)
            .collect::<String>()
    );
    assert_eq!(r["failed_requests"], 0);
    let work = &r["calibration"]["work"];
    if case == "fanout" {
        assert_eq!(r["operations"], 1_010_000_000);
    }
    if case == "volume" {
        assert_eq!(r["operations"], 9_600_000);
        assert_eq!(r["calibration"]["classification"], "insufficient_evidence");
        assert!(
            r["calibration"]["runs"]
                .as_array()
                .unwrap()
                .iter()
                .all(|run| run["failed_requests"] == 0)
        );
    }
    println!(
        "{}",
        json!({"case":case,"seconds":elapsed,"selected_operations":r["operations"],"selected_requests":r["requests"],"work":work,"runs":r["calibration"]["runs"].as_array().unwrap().len()})
    );
}
