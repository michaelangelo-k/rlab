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

fn check_models(docs: &mut Examples) {
    let [scene] = take(docs, "docs/manual/scene.md");
    let [load] = take(docs, "docs/manual/scenarios.md");
    let [checks] = take(docs, "docs/manual/invariants.md");
    let report = invoke(&scene, &load, &checks, &["run"], 0);
    assert_eq!(report["requests"], 10000);
    assert_eq!(report["routes"]["data.read"]["attempts"], 20000);
    let [range] = take(docs, "docs/manual/exploration.md");
    let plan = invoke_all(&range, &load, &checks, &["plan"], 0);
    assert_eq!(plan["total_configurations"], 3);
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
            vec![serde_yaml_ng::from_str(&stdout).unwrap()]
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
    let [requests] = take(docs, "docs/reference/api.md");
    let workspace = Workspace::new("examples/timeout");
    let values = workspace.rpc(&requests, "--json", &[0, 0, 0, 0]);
    assert_eq!(values[2]["result"]["data"][0]["requests"], 1000);
    assert_eq!(values[3]["result"]["data"][0]["tick_ms"], 405);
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
