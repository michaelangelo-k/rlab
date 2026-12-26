//! Execute the manual's fenced inputs with the same CLI a reader would use.
mod support;

use serde_json::Value;
use std::{
    collections::BTreeMap,
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};
use support::{invoke, invoke_all};

// Each document supplies a different context for its fragments. A new block
// needs a context too, so report untested blocks rather than skipping them.
type Examples = BTreeMap<String, Vec<String>>;

fn collect(dir: &Path, docs: &mut Examples) {
    for entry in fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        let path = entry.path();
        if entry.file_type().unwrap().is_dir() {
            collect(&path, docs);
        } else if path.extension().is_some_and(|ext| ext == "md") {
            let source = fs::read_to_string(&path).unwrap();
            let mut lines = source.lines();
            while let Some(line) = lines.next() {
                if matches!(line.trim(), "```yaml" | "```yml" | "```json" | "```jsonl") {
                    let mut block = String::new();
                    loop {
                        let line = lines
                            .next()
                            .unwrap_or_else(|| panic!("unclosed fence in {path:?}"));
                        if line.trim() == "```" {
                            break;
                        }
                        block.push_str(line);
                        block.push('\n');
                    }
                    docs.entry(path.to_str().unwrap().replace('\\', "/"))
                        .or_default()
                        .push(block);
                }
            }
        }
    }
}

fn take<const N: usize>(docs: &mut Examples, path: &str) -> [String; N] {
    docs.remove(path)
        .unwrap_or_default()
        .try_into()
        .unwrap_or_else(|snippets: Vec<_>| {
            panic!(
                "{path}: {} input snippets, expected {N}. Update the executable example contexts.",
                snippets.len()
            )
        })
}

fn yaml(source: &str) -> Value {
    serde_yaml_ng::from_str(source).unwrap()
}

fn apply_field(target: &mut Value, snippet: &str) {
    let field = yaml(snippet);
    let fields = field.as_object().unwrap();
    assert_eq!(fields.len(), 1, "{snippet}");
    target.as_object_mut().unwrap().extend(fields.clone());
}

fn check_models(docs: &mut Examples) {
    let [scene, scenarios, rules] = take(docs, "docs/architecture/explicit-inputs.md");
    let outage = invoke(&scene, &scenarios, &rules, &["run"], 1);
    assert_eq!(outage["failed_requests"], 100);
    assert_eq!(outage["routes"]["audit.write"]["attempts"], 900);

    // The opening model is executed in tests/inputs.rs. Here we insert
    // each alternative field where the manual tells readers to put it.
    let [scene, short, points, histogram] = take(docs, "docs/manual/scene.md");
    let [scenarios, calibration, traffic, journeys, events] =
        take(docs, "docs/manual/scenarios.md");
    let [rules] = take(docs, "docs/manual/invariants.md");
    let validate = &["run", "--validate-only"];
    let curves = take::<3>(docs, "docs/architecture/curves.md");
    for field in [short, points, histogram].into_iter().chain(curves) {
        let mut model = yaml(&scene);
        let route = &mut model["actors"][0]["routes"][0];
        route.as_object_mut().unwrap().remove("local_work_ms");
        apply_field(route, &field);
        invoke(&model.to_string(), &scenarios, &rules, validate, 0);
    }
    for field in [traffic, events] {
        let mut config = yaml(&scenarios);
        apply_field(&mut config["scenarios"][0], &field);
        invoke(&scene, &config.to_string(), &rules, validate, 0);
    }

    let mut study = yaml(include_str!("../examples/calibration/scenarios.yaml"));
    apply_field(&mut study, &calibration);
    invoke(
        include_str!("../examples/calibration/scene.yaml"),
        &study.to_string(),
        include_str!("../examples/calibration/invariants.yaml"),
        validate,
        0,
    );

    let mut chain = yaml(include_str!("fixtures/chain/scenarios.yaml"));
    apply_field(&mut chain["scenarios"][0], &journeys);
    let report = invoke(
        include_str!("fixtures/chain/scene.yaml"),
        &chain.to_string(),
        include_str!("fixtures/chain/invariants.yaml"),
        &["run"],
        1,
    );
    assert_eq!(report["failed_requests"], 2000);

    let [range] = take(docs, "docs/manual/exploration.md");
    let mut store = yaml(include_str!("../examples/black-friday/scene.yaml"));
    let search = store["actors"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|actor| actor["name"] == "search")
        .unwrap();
    apply_field(search, &range);
    let plan = invoke_all(
        &store.to_string(),
        include_str!("../examples/black-friday/scenarios.yaml"),
        include_str!("../examples/black-friday/invariants.yaml"),
        &["plan"],
        0,
    );
    assert_eq!(plan["total_configurations"], 11);
}

// RPC inputs use relative filenames, including recordings. Keep generated
// files out of the examples and give each session a fresh directory.
struct Workspace(PathBuf);

impl Workspace {
    fn new(source: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "rlab-manual-{}-{}",
            std::process::id(),
            Path::new(source).file_name().unwrap().to_str().unwrap()
        ));
        fs::create_dir(&dir).unwrap();
        for name in ["scene.yaml", "scenarios.yaml", "invariants.yaml"] {
            fs::copy(Path::new(source).join(name), dir.join(name)).unwrap();
        }
        Self(dir)
    }

    fn rpc(&self, requests: &str, format: &str, codes: &[u8]) -> Vec<Value> {
        let mut process = Command::new(env!("CARGO_BIN_EXE_rlab"))
            .current_dir(&self.0)
            .args(["api", "--stdio", format])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        process
            .stdin
            .take()
            .unwrap()
            .write_all(requests.as_bytes())
            .unwrap();
        let output = process.wait_with_output().unwrap();
        assert!(output.status.success());
        let stdout = String::from_utf8(output.stdout).unwrap();
        let replies: Vec<Value> = if format == "--yaml" {
            vec![yaml(&stdout)]
        } else {
            stdout
                .lines()
                .map(|line| serde_json::from_str(line).unwrap())
                .collect()
        };
        assert_eq!(replies.len(), codes.len(), "{requests}");
        for (reply, code) in replies.iter().zip(codes) {
            assert_eq!(
                reply["result"]["code"], *code,
                "{requests} error: {}",
                reply["error"]
            );
        }
        replies
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn check_rpc(docs: &mut Examples) {
    let [version, describe, promotion, start, collect] = take(docs, "docs/reference/rpc.md");
    let store = Workspace::new("examples/black-friday");
    let engine = store.rpc(&version, "--json", &[0]);
    assert_eq!(
        engine[0]["result"]["data"]["engine"],
        env!("CARGO_PKG_VERSION")
    );
    let graph = store.rpc(&describe, "--yaml", &[0]);
    assert_eq!(graph[0]["result"]["data"]["journey"], "buy");
    let chain = Workspace::new("tests/fixtures/chain");
    let replay = chain.rpc(&promotion, "--json", &[1, 0, 0, 0, 0]);
    assert_eq!(replay[2]["result"]["data"][0]["tick_ms"], 459);
    let job = store.rpc(&(start + &collect), "--json", &[0, 0, 1]);
    assert_eq!(job[2]["result"]["data"]["executed"], 11);

    let [queries, inspect] = take(docs, "docs/reference/api.md");
    let recording = Command::new(env!("CARGO_BIN_EXE_rlab"))
        .current_dir(&store.0)
        .args([
            "run",
            "scene.yaml",
            "scenarios.yaml",
            "invariants.yaml",
            "--replicas",
            "search=15",
            "--record",
            "new.rlab",
        ])
        .output()
        .unwrap();
    assert_eq!(recording.status.code(), Some(1));
    let read = store.rpc(&(queries + &inspect), "--json", &[0; 7]);
    let event = &read[4]["result"]["data"]["events"][0];
    assert_eq!(event["count"], 4);
    assert_eq!(event["tick_ms"], 1015);
    assert_eq!(read[5]["result"]["data"][0]["tick_ms"], event["tick_ms"]);

    let trace = &read[6]["result"]["data"];
    assert_eq!(trace["group_count"], event["count"]);
    assert!(trace["events"].as_array().unwrap().iter().any(|replayed| {
        ["tick_ms", "target", "kind", "operation", "root"]
            .iter()
            .all(|&key| replayed[key] == event[key])
    }));
}

#[test]
fn executable_documentation() {
    let mut docs = Examples::new();
    collect(Path::new("docs"), &mut docs);
    check_models(&mut docs);
    check_rpc(&mut docs);
    assert!(
        docs.is_empty(),
        "Untested documentation examples: {:?}",
        docs.keys()
    );
}
