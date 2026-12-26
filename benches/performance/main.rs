//! Process-level release benchmarks. See docs/performance for the workload definitions.
mod cases;
#[path = "../../tests/support/star.rs"]
mod fanout_fixture;

use cases::Case;
use serde_json::{Value, json};
use std::{env, fs, path::PathBuf, process::Command, time::Instant};

const INPUTS: [&str; 3] = ["scene.yaml", "scenarios.yaml", "invariants.yaml"];

struct Bench {
    dir: PathBuf,
    binary: PathBuf,
    trial: u32,
}

impl Drop for Bench {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

impl Bench {
    fn write(&self, case: &Case) {
        for (file, data) in INPUTS
            .iter()
            .zip([&*case.scene, &*case.scenarios, case.rules])
        {
            fs::write(self.dir.join(file), data).unwrap();
        }
    }

    fn measure(&self, label: &str, cmd: &str, flags: &[&str]) -> (Value, Value) {
        let (row, response, _) = self.capture(label, cmd, flags);
        (row, response)
    }

    fn capture(&self, label: &str, cmd: &str, flags: &[&str]) -> (Value, Value, Vec<u8>) {
        let mut child = Command::new("/usr/bin/time");
        #[cfg(target_os = "macos")]
        child.arg("-lp");
        #[cfg(target_os = "linux")]
        child.args(["-f", "user %U\nsys %S\n%M maximum resident set size"]);
        child
            .env("LC_ALL", "C")
            .current_dir(&self.dir)
            .arg(&self.binary)
            .arg(cmd);
        if matches!(cmd, "run" | "replay" | "explore") {
            child.args(INPUTS);
        }
        child.args(flags).arg("--json");
        let start = Instant::now();
        let out = child.output().expect("launch /usr/bin/time");
        let elapsed = start.elapsed().as_secs_f64();
        let code = out.status.code();
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            code == Some(0) || (code == Some(1) && cmd == "run"),
            "{label} {cmd} {flags:?} exited {code:?} {} {stderr}",
            String::from_utf8_lossy(&out.stdout)
        );
        let field = |key: &str| {
            stderr
                .lines()
                .find(|line| line.contains(key))
                .unwrap_or_else(|| panic!("missing {key} in /usr/bin/time stderr: {stderr}"))
        };
        let cpu = |kind| {
            field(kind)
                .split_whitespace()
                .nth(1)
                .unwrap()
                .parse::<f64>()
                .unwrap()
        };
        let rss = field("maximum resident set size")
            .split_whitespace()
            .next()
            .unwrap()
            .parse::<u64>()
            .unwrap();
        let mut row = json!({
            "case":label, "trial": self.trial, "exit":code, "wall_s":elapsed,
            "user_s":cpu("user "), "sys_s":cpu("sys "),
            "peak_bytes":rss * if cfg!(target_os = "linux") {1024} else {1},
            "response_bytes":out.stdout.len()
        });
        let response: Value = serde_json::from_slice(&out.stdout).expect("rlab --json");
        if cmd == "run" {
            for key in [
                "requests",
                "operations",
                "failed_requests",
                "peak_live_operations",
            ] {
                row[key] = response[0][key].clone();
            }
            if let Some(idx) = flags.iter().position(|&s| s == "--record") {
                row["file_bytes"] = fs::metadata(self.dir.join(flags[idx + 1]))
                    .unwrap()
                    .len()
                    .into();
            }
        }
        (row, response, out.stdout)
    }

    fn run(&self, case: &Case, flags: &[&str]) -> Value {
        self.write(case);
        let (mut row, out) = self.measure(&case.name, "run", flags);
        let report = &out[0];
        let name = &case.name;
        assert_eq!(report["requests"], case.requests, "{name}");
        assert_eq!(report["operations"], case.operations, "{name}");
        assert_eq!(report["failed_requests"], case.failed_requests, "{name}");
        if case.failed_requests == 0 {
            assert_eq!(row["exit"], 0, "{name} {report}");
        }
        row["duration_ms"] = case.duration_ms.into();
        println!("{row}");
        out
    }

    fn archive(&self, case: &Case, mode: &str, interval: Option<&str>, control: &Value) {
        let mut flags = vec!["--record", "test.rlab", "--mode", mode];
        if let Some(ms) = interval {
            flags.extend(["--checkpoint", ms]);
        }
        assert_eq!(&self.run(case, &flags), control, "recording changed result");
    }

    fn series(&self, label: &str, width: &str, expected: usize) {
        let (row, data) = self.measure(
            label,
            "series",
            &[
                "test.rlab",
                "--metric",
                "pool.open_connections",
                "--bucket",
                width,
            ],
        );
        let points = data["points"].as_array().unwrap();
        assert_eq!(points.len(), expected);
        assert!(points.iter().all(|p| p["max"].as_u64().unwrap() > 0));
        println!("{row}");
    }

    fn recordings(&self) {
        let file = self.dir.join("test.rlab");
        let mut case = cases::path("off".into(), 10_000, 10_000, 2, 1);
        let control = self.run(&case, &[]);
        // Recording requires the reference executor. Separate its cost
        // from the cost of writing the recording.
        case.name = "off-reference".into();
        assert_eq!(self.run(&case, &["--executor", "reference"]), control);
        for (mode, interval) in [
            ("metrics", None),
            ("replay", Some("1s")),
            ("replay", Some("100ms")),
            ("detailed", Some("1s")),
        ] {
            case.name = format!("{mode}{}", interval.unwrap_or(""));
            self.archive(&case, mode, interval, &control);
            if mode == "replay" && interval == Some("1s") {
                // Seek non-monotonically, including a checkpoint, one
                // interior frame, and the final tick of a full bucket.
                for t in ["9999ms", "2673ms", "5000ms"] {
                    let (direct, a) = self.measure(
                        &format!("direct-{t}"),
                        "replay",
                        &["--scenario", "bench", "--at", t],
                    );
                    let (seek, b) = self.measure(
                        &format!("inspect-{t}"),
                        "inspect",
                        &["test.rlab", "--at", t],
                    );
                    assert_eq!(a, b, "restored frame differs at {t}");
                    println!("{direct}\n{seek}");
                }
                // Two ms of drain form the final partial bucket.
                self.series("series-1s", "1s", 11);
                self.series("series-5s", "5s", 3);
                self.series("series-10ms", "10ms", 1001);
            }
            fs::remove_file(&file).unwrap();
        }
        let mut long = cases::path("off-long".into(), 1_000_000, 1000, 2, 1);
        let control = self.run(&long, &[]);
        long.name = "off-reference-long".into();
        assert_eq!(self.run(&long, &["--executor", "reference"]), control);
        long.name = "metrics-long".into();
        self.archive(&long, "metrics", None, &control);
        self.series("series-long", "1s", 1001);
        fs::remove_file(file).unwrap();
    }

    fn sweeps(&self) {
        for n in [1, 10, 100, 1000] {
            let mut case = cases::path(format!("sweep-{n}"), 10, 10_000, 1, 1);
            case.scene = case
                .scene
                .replace("replicas: 1", &format!("replicas: {{min: 1, max: {n}}}"));
            self.write(&case);
            let (mut row, grid) = self.measure(
                &case.name,
                "explore",
                &["--vary", "api.replicas", "--budget", &n.to_string()],
            );
            assert_eq!(grid["executed"], n);
            assert_eq!(grid["passed"], n);
            for point in grid["configurations"].as_array().unwrap() {
                assert_eq!(point["reports"][0]["operations"], case.operations);
            }
            row["configurations"] = n.into();
            println!("{row}");
        }
    }

    fn fanout(&self) {
        for limit in [4000, 1600] {
            for ticks in [50, 10_000] {
                let (scene, load) = fanout_fixture::star(100, limit, ticks, 42);
                for (file, data) in INPUTS.into_iter().zip([
                    scene.to_string(),
                    load.to_string(),
                    "invariants: []".into(),
                ]) {
                    fs::write(self.dir.join(file), data).unwrap();
                }
                let mut reference = None;
                for executor in ["reference", "fanout"] {
                    // The long case measures throughput. Only the short
                    // case has an independent, byte-for-byte comparison.
                    if ticks > 50 && executor == "reference" {
                        continue;
                    }
                    let label = format!("star-{limit}-{ticks}ms-{executor}");
                    let (mut row, report, bytes) =
                        self.capture(&label, "run", &["--executor", executor]);
                    let roots = ticks * 1_000;
                    let lost = report[0]["failed_requests"].as_u64().unwrap();
                    assert_eq!(row["exit"], u64::from(limit == 1600));
                    assert_eq!(row["requests"], roots);
                    assert_eq!(lost > 0, limit == 1600);
                    // A first-pool refusal prevents all 99 remaining calls.
                    assert_eq!(row["operations"], roots * 101 - lost * 99);
                    if let Some(expected) = reference.take() {
                        assert!(bytes == expected, "different JSON for {label}");
                    } else if executor == "reference" {
                        reference = Some(bytes);
                    }
                    row["duration_ms"] = ticks.into();
                    println!("{row}");
                }
            }
        }
    }

    fn examples(&self) {
        for (name, requests) in [
            ("black-friday", 174_000),
            ("cascading-failure", 135_000),
            ("tail-latency", 60_000),
        ] {
            let source = PathBuf::from("examples").join(name);
            for file in INPUTS {
                fs::copy(source.join(file), self.dir.join(file)).unwrap();
            }
            let mut flags = Vec::new();
            if name == "black-friday" {
                flags.extend(["--replicas", "search=18"]);
            }
            let mut control = None;
            for mode in ["off", "replay"] {
                if mode == "replay" {
                    flags.extend([
                        "--record",
                        "test.rlab",
                        "--mode",
                        "replay",
                        "--checkpoint",
                        "1s",
                    ]);
                }
                let (row, out) = self.measure(&format!("{name}-{mode}"), "run", &flags);
                assert_eq!(row["exit"], 1, "the example should detect a violation");
                assert_eq!(out[0]["requests"], requests);
                if let Some(expected) = control {
                    assert_eq!(out, expected);
                    fs::remove_file(self.dir.join("test.rlab")).unwrap();
                }
                println!("{row}");
                control = Some(out);
            }
        }
    }
}

fn main() {
    let args: Vec<_> = env::args().skip(1).filter(|s| s != "--bench").collect();
    if args.is_empty() {
        eprintln!(
            "Usage: cargo bench --bench performance -- BINARY core|long|recordings|sweeps|examples|fanout|smoke [TRIALS]"
        );
        return;
    }
    assert!((2..=3).contains(&args.len()));
    let binary = fs::canonicalize(&args[0]).expect("build a release binary first");
    let trials: u32 = args.get(2).map_or(1, |s| s.parse().unwrap());
    assert!(trials > 0);
    let dir = env::temp_dir().join(format!("rlab-perf-{}", std::process::id()));
    fs::create_dir(&dir).expect("unique benchmark directory");
    let mut bench = Bench {
        dir,
        binary,
        trial: 1,
    };
    for trial in 1..=trials {
        bench.trial = trial;
        match args[1].as_str() {
            "fanout" => bench.fanout(),
            "examples" => bench.examples(),
            "recordings" => bench.recordings(),
            "sweeps" => bench.sweeps(),
            "core" => {
                for case in cases::core() {
                    bench.run(&case, &[]);
                }
            }
            "long" => {
                bench.run(&cases::volume(600), &[]);
            }
            "smoke" => {
                bench.run(&cases::path("smoke".into(), 100, 1000, 2, 1), &[]);
            }
            _ => panic!("unknown suite"),
        }
    }
}
