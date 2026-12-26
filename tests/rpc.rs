use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

struct Client {
    yaml: bool,
    child: Child,
    tx: Option<ChildStdin>,
    rx: BufReader<ChildStdout>,
}

impl Client {
    fn new(yaml: bool) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_rlab"))
            .args(["api", "--stdio", if yaml { "--yaml" } else { "--json" }])
            .current_dir("tests/fixtures/chain")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        Self {
            yaml,
            tx: child.stdin.take(),
            rx: BufReader::new(child.stdout.take().unwrap()),
            child,
        }
    }
    fn send(&mut self, frame: &str) {
        writeln!(self.tx.as_mut().unwrap(), "{frame}").unwrap();
    }
    fn receive(&mut self) -> Value {
        let mut line = String::new();
        assert_ne!(self.rx.read_line(&mut line).unwrap(), 0);
        serde_json::from_str(&line).unwrap()
    }
    fn receive_yaml(&mut self) -> Value {
        let mut document = String::new();
        loop {
            let mut line = String::new();
            assert_ne!(self.rx.read_line(&mut line).unwrap(), 0);
            if line == "...\n" {
                break;
            }
            document.push_str(&line);
        }
        assert!(document.starts_with("---\n"));
        serde_yaml_ng::from_str::<Value>(&document).unwrap()
    }
    fn call(&mut self, method: &str, params: Value) -> Value {
        let frame = json!({"jsonrpc":"2.0","id":"c","method":method,"params":params});
        let reply = if self.yaml {
            self.send(&format!(
                "---\n{}...",
                serde_yaml_ng::to_string(&frame).unwrap()
            ));
            self.receive_yaml()
        } else {
            self.send(&frame.to_string());
            self.receive()
        };
        assert_eq!(reply["id"], "c", "{reply}");
        assert_eq!(reply["jsonrpc"], "2.0");
        reply
    }
    fn finish(mut self) {
        drop(self.tx.take());
        assert!(self.child.wait().unwrap().success());
        assert!(self.rx.fill_buf().unwrap().is_empty());
    }
}

#[test]
fn malformed_frames_cannot_change_or_end_the_session() {
    let mut client = Client::new(false);
    client.send("{");
    assert_eq!(client.receive()["error"]["code"], -32700);
    client.send(
        r#"{"jsonrpc":"2.0","id":9,"method":"system.version","method":"system.capabilities"}"#,
    );
    assert_eq!(client.receive()["error"]["code"], -32700);
    client.send(r#"{"id":1,"method":"system.version"}"#);
    assert_eq!(client.receive()["error"]["code"], -32600);
    client.send(r#"{"jsonrpc":"2.0","method":"system.version"}"#);
    // Previous line was a notification. A reply there would desynchronize us.
    assert_eq!(
        client.call("bad.method", json!({}))["error"]["code"],
        -32601
    );
    assert_eq!(
        client.call("system.version", json!({}))["result"]["code"],
        0
    );
    client.finish();
}

fn study() -> Value {
    json!({"scene":"scene.yaml","scenarios":"scenarios.yaml","invariants":"invariants.yaml"})
}

#[test]
fn asynchronous_results_are_identical_to_synchronous_execution_and_consumed_once() {
    let mut client = Client::new(false);
    for method in ["experiment.run", "experiment.explore"] {
        let direct = client.call(method, study());
        assert_eq!(direct["result"]["code"], 1, "{direct}");
        let mut input = study();
        input["async"] = json!(true);
        let started = client.call(method, input);
        let job = started["result"]["data"]["job"].as_u64().unwrap();
        let other = client.call("experiment.run", study());
        assert_eq!(other["error"]["code"], -32001);
        let progress = client.call("experiment.progress", json!({"job":job}));
        assert_eq!(progress["result"]["data"]["job"], job);
        assert!(progress["result"]["data"]["tick_ms"].is_u64());
        let reply = client.call("job.result", json!({"job":job,"wait":true}));
        assert_eq!(reply, direct);
        let stale = client.call("job.result", json!({"job":job}));
        assert_eq!(stale["error"]["code"], -32002);
    }
    client.finish();
}

#[test]
fn cancellation_releases_job_and_never_returns_a_partial_report() {
    let mut client = Client::new(false);
    let params = json!({
        "scene":{"actors":[{"type":"service","name":"web","workers":200,
            "routes":[{"endpoint_name":"index","protocol":"http1","local_work_ms":1}]}]},
        "scenarios":{"scenarios":[{"name":"load","duration":"600s",
            "workload":[{"journey":"web.index","rps":10000}]}]},
        "invariants":{"invariants":[]},"async":true
    });
    let started = client.call("experiment.run", params.clone());
    let job = started["result"]["data"]["job"].as_u64().unwrap();
    let pending = client.call("job.result", json!({"job":job}));
    assert_eq!(pending["error"]["code"], -32003, "{pending}");
    let status = client.call("job.status", json!({"job":job}));
    assert_eq!(status["result"]["data"]["state"], "running");
    let wrong = client.call("job.cancel", json!({"job":job+1}));
    assert_eq!(wrong["error"]["code"], -32002);
    let cancelled = client.call("experiment.cancel", json!({"job":job}));
    assert_eq!(cancelled["result"]["code"], 0);
    let reply = client.call("job.result", json!({"job":job,"wait":true}));
    assert_eq!(reply["error"]["code"], -32004, "{reply}");
    assert!(reply.get("result").is_none());
    let next = client.call("experiment.run", params);
    assert_eq!(next["result"]["data"]["job"], job + 1);
    // EOF must cancel and join the second job.
    client.finish();
}

#[test]
fn yaml_documents_match_json_and_survive_a_bad_frame() {
    let mut json_client = Client::new(false);
    let expected = json_client.call("experiment.plan", study());
    assert_eq!(expected["result"]["code"], 0);
    json_client.finish();
    let mut client = Client::new(true);
    client.send("---\njsonrpc: '2.0'\nid: 9\nid: 10\nmethod: system.version\n...");
    client.send("---\njsonrpc: '2.0'\nid: c\nmethod: experiment.plan\nparams:\n  scene: scene.yaml\n  scenarios: scenarios.yaml\n  invariants: invariants.yaml\n...");
    assert_eq!(client.receive_yaml()["error"]["code"], -32700);
    assert_eq!(client.receive_yaml(), expected);
    client.finish();
}

#[test]
fn one_session_opens_a_recording_and_inspects_it_without_repeating_the_path() {
    let mut client = Client::new(false);
    let path = std::env::temp_dir().join(format!("rlab-session-{}.rlab", std::process::id()));
    let mut config = study();
    config["record"] = json!(path);
    config["checkpoint_ms"] = json!(200);
    let run = client.call("experiment.run", config);
    assert_eq!(run["result"]["code"], 1, "{run}");
    let opened = client.call("recording.open", json!({"path":path}));
    assert_eq!(opened["result"]["code"], 0);
    let stored = client.call("recording.report", json!({}));
    assert_eq!(stored["result"]["data"], run["result"]["data"]);
    let mut replay = study();
    replay["scenario"] = json!("promotion");
    replay["at_ms"] = json!(459);
    let expected = client.call("simulation.replay", replay);
    let resumed = client.call("simulation.inspect", json!({"at_ms":459}));
    assert_eq!(resumed["result"]["code"], 0);
    assert_eq!(resumed, expected);
    assert_eq!(
        client.call("recording.close", json!({}))["result"]["code"],
        0
    );
    assert_eq!(
        client.call("recording.report", json!({}))["error"]["code"],
        -32602
    );
    client.finish();
    std::fs::remove_file(path).unwrap();
}

#[test]
fn oversized_input_is_drained_and_batch_notifications_do_not_emit_replies() {
    let mut client = Client::new(false);
    client.send(&"a".repeat(16 * 1024 * 1024 + 1));
    assert_eq!(client.receive()["error"]["code"], -32700);
    client.send(r#"[{"jsonrpc":"2.0","method":"system.version"},{"jsonrpc":"2.0","id":9,"method":"system.version"}]"#);
    let batch = client.receive();
    assert_eq!(batch.as_array().unwrap().len(), 1);
    assert_eq!(batch[0]["id"], 9);
    assert_eq!(
        batch[0]["result"]["data"]["engine"],
        env!("CARGO_PKG_VERSION")
    );
    client.finish();
}

#[test]
fn inline_models_validate_in_both_encodings_before_creating_a_recording() {
    let path =
        std::env::temp_dir().join(format!("rlab-invalid-schema-{}.rlab", std::process::id()));
    let params = json!({
        "scene":{"actors":[{"type":"service","name":"api","workers":8,
            "routes":[{"endpoint_name":"get","protocol":"http1","local_work_ms":1}]}]},
        "scenarios":{"scenarios":[{"name":"load","duration":"5ms",
            "workload":[{"journey":"api.get","rps":1000}]}]}
    });
    let mut malformed = params.clone();
    malformed["invariants"] = json!({"invariants":[]});
    malformed["record"] = json!(path);
    malformed["scene"]["actors"][0]["routes"][0]
        .as_object_mut()
        .unwrap()
        .remove("protocol");
    let mut mixed = malformed.clone();
    mixed["scene"] = params["scene"].clone();
    mixed["scenarios"]["schema_version"] = json!(2);
    for yaml in [true, false] {
        let mut client = Client::new(yaml);
        let mut send = |method: &str, data: &Value| client.call(method, data.clone());
        let version = send("system.version", &json!({}));
        assert_eq!(
            version["result"]["data"],
            json!({"engine":env!("CARGO_PKG_VERSION")})
        );
        for (invalid, field) in [(&malformed, "protocol"), (&mixed, "schema_version")] {
            let error = send("experiment.run", invalid);
            assert_eq!(error["error"]["code"], -32602, "{error}");
            assert!(
                error["error"]["message"].as_str().unwrap().contains(field),
                "{error}"
            );
            assert!(!path.exists());
        }
        let graph = send("model.describe", &params);
        assert_eq!(
            graph["result"]["data"]["nodes"][0]["declarations"],
            json!([{"endpoint_name":"get","protocol":"http1"}])
        );
        client.finish();
    }
}

#[path = "support/star.rs"]
mod fanout_fixture;

#[test]
fn execution_choices_and_refusal_match_the_cli_over_stdio() {
    let (scene, scenarios) = fanout_fixture::star(3, 10, 4, 42);
    for yaml in [false, true] {
        let mut client = Client::new(yaml);
        let mut input =
            json!({"scene":scene, "scenarios":scenarios, "invariants":{"invariants":[]}});
        let mut check = input.clone();
        check["explain"] = json!(true);
        let plan = client.call("model.validate", check);
        assert_eq!(
            plan["result"]["data"][0]["execution"]["summary"], "fanout",
            "{plan}"
        );
        let mut cli = Command::new(env!("CARGO_BIN_EXE_rlab"));
        let dir = std::env::temp_dir().join(format!("rlab-stdio-star-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        for doc in ["scene", "scenarios", "invariants"] {
            let path = dir.join(doc);
            std::fs::write(&path, input[doc].to_string()).unwrap();
        }
        let out = cli
            .current_dir(&dir)
            .args([
                "run",
                "scene",
                "scenarios",
                "invariants",
                "--executor",
                "reference",
                "--json",
            ])
            .output()
            .unwrap();
        std::fs::remove_dir_all(dir).unwrap();
        assert_eq!(out.status.code(), Some(1));
        let expected: Value = serde_json::from_slice(&out.stdout).unwrap();
        for mode in ["auto", "fanout", "reference"] {
            input["executor"] = json!(mode);
            let result = client.call("experiment.run", input.clone());
            assert_eq!(result["result"]["code"], 1, "{result}");
            assert_eq!(result["result"]["data"], expected);
        }
        input["executor"] = json!("fanout");
        input["scene"]["actors"][1]["replicas"] = json!(2);
        let rejected = client.call("experiment.run", input);
        assert!(
            rejected["error"]["message"]
                .as_str()
                .unwrap()
                .contains("fanout is ineligible"),
            "{rejected}"
        );
        client.finish();
    }
}
