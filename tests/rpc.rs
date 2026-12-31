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
fn inspecting_one_group_member_preserves_its_real_tree_and_matches_detailed_events() {
    let mut client = Client::new(false);
    let mut member = None;
    for mode in [1, 50] {
        let path =
            std::env::temp_dir().join(format!("rlab-member-{}-{mode}.rlab", std::process::id()));
        let mut input = study();
        input["checkpoint_ms"] = json!(mode);
        input["record"] = json!(path);
        let run = client.call("experiment.run", input);
        assert_eq!(run["result"]["code"], 1, "{run}");
        let first = client.call(
            "events.query",
            json!({
                "path":path, "target":"checkout.submit","failures_only":true,"limit":1
            }),
        );
        let mut anchor = first["result"]["data"]["events"][0].clone();
        let count = anchor.as_object_mut().unwrap().remove("count").unwrap();
        anchor["path"] = json!(path);
        let reply=client.call("request.inspect",json!({"path":path,"logical_operation":anchor["logical_operation"],"kind":anchor["kind"]}));
        assert_eq!(reply["result"]["code"], 0, "{reply}");
        let trace = &reply["result"]["data"];
        assert_eq!(trace["group_count"], count);
        assert!(trace["from_ms"].as_f64().unwrap() > 0.0);
        assert!(trace["from_ms"].as_f64().unwrap() + 100.0 <= anchor["tick_ms"].as_f64().unwrap());
        assert!(trace["to_ms"].as_f64().unwrap() >= anchor["tick_ms"].as_f64().unwrap());
        let calls = trace["requests"].as_array().unwrap();
        // Pricing gates payment. Both are children of checkout despite
        // their serial execution, and ten incoming requests share a tick.
        assert_eq!(calls.len(), 3);
        assert_eq!(
            calls[0],
            json!({"id":anchor["root"],"parent":null,"attempt":1})
        );
        for child in &calls[1..] {
            assert_eq!(child["parent"], anchor["root"]);
            assert_eq!(child["attempt"], 1);
        }
        if mode == 1 {
            assert_eq!(count, 1);
            member = Some(trace["events"].clone());
            let invalid = client.call(
                "request.inspect",
                json!({"path":path,"logical_operation":"absent","kind":anchor["kind"]}),
            );
            assert!(
                invalid["error"]["message"]
                    .as_str()
                    .unwrap()
                    .contains("absent")
            );
        } else {
            assert_eq!(count, 1);
            let recorded = client.call("events.query", json!({"path":path,"root":anchor["root"]}));
            assert_eq!(trace["events"], recorded["result"]["data"]["events"]);
            assert_eq!(&trace["events"], member.as_ref().unwrap());
        }
        std::fs::remove_file(path).unwrap();
    }
    client.finish();
}

#[test]
fn inspecting_a_refused_retry_keeps_the_first_attempt_until_release() {
    let mut client = Client::new(false);
    // Four callers contend for one database session. The winner times
    // out, retries while the session is still held and fails.
    // The first attempt runs for another 15 ms. A 64 ms timeout
    // crosses 65 one-millisecond checkpoints including tick zero.
    // The later burst is shorter than the inspection limit, even when
    // the most recent checkpoint predates launch by over 10,000 ticks.
    let mut previous = None;
    for (start, timeout, checkpoint) in [
        (0, 5, 1),
        (0, 64, 1),
        (0, 64, 1000),
        (10_005, 5, 1000),
        (10_005, 5, 20_000),
    ] {
        let path = std::env::temp_dir().join(format!(
            "rlab-refusal-{}-{start}-{timeout}-{checkpoint}.rlab",
            std::process::id()
        ));
        let input = json!({
            "record":path, "checkpoint_ms":checkpoint, "invariants":"invariants.yaml",
            "scene":{"actors":[
                {"id":"checkout","name":"checkout","workers":4,
                 "routes":[{"id":"submit","endpoint_name":"submit","latency_ms":{"p0":timeout+15,"p100":timeout+15},"protocol":"http1"}],
                 "connections":[{"target":"orders","protocol":"postgres_simple","timeout_ms":timeout,
                                 "pool":{"size":4},"retry":{"max_attempts":2}}]},
                {"id":"orders","name":"orders","workers":1,"max_connections":1,
                 "operations":[{"id":"insert","operation_name":"insert","protocol":"postgres_simple",
                                "latency_ms":{"p0":timeout+15,"p100":timeout+15},"on_disconnect":"continue"}]}]},
            "scenarios":{"scenarios":[{"name":"morning","duration":format!("{}ms", start+1),
                "workload":[{"id":"w0001","journey":"checkout.submit","rps":4000,"start":format!("{start}ms")}],
                "journeys":[{"entry":"checkout.submit","calls":[{"id":"c0001","target":"orders.insert"}]}]}]}
        });
        let run = client.call("experiment.run", input);
        assert_eq!(run["result"]["code"], 1, "{run}");
        let opened = client.call("recording.open", json!({"path":path}));
        assert_eq!(opened["result"]["code"], 0, "{opened}");
        let rows = client.call("events.query", json!({"kind":"connection_limit"}));
        let refusals = &rows["result"]["data"]["events"];
        assert_eq!(refusals.as_array().unwrap().len(), 7);
        let mut retry = refusals[6].clone();
        assert_eq!(retry["tick_ms"], start + timeout);
        retry.as_object_mut().unwrap().remove("count");
        let result = client.call(
            "request.inspect",
            json!({"logical_operation":retry["logical_operation"],"kind":retry["kind"]}),
        );
        client.call("recording.close", json!({}));
        std::fs::remove_file(path).unwrap();
        assert_eq!(result["result"]["code"], 0, "{result}");
        let data = &result["result"]["data"];
        assert_eq!(
            data["requests"][2],
            json!({"id":retry["operation"],"parent":retry["root"],"attempt":2})
        );
        let last = data["events"].as_array().unwrap().last().unwrap();
        assert_eq!(last["kind"], "released");
        assert_eq!(last["operation"], data["requests"][1]["id"]);
        assert_eq!(last["tick_ms"], start + timeout + 15);
        assert!(data["to_ms"].as_f64().unwrap() >= (start + timeout + 15) as f64);
        let history = (&data["requests"], &data["events"]);
        if let Some((at, delay, requests, events)) = &previous
            && (*at, *delay) == (start, timeout)
        {
            assert_eq!(history, (requests, events));
        }
        previous = Some((start, timeout, history.0.clone(), history.1.clone()));
    }
    client.finish();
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
        "scene":{"actors":[{"id":"web","name":"web","workers":200,
            "routes":[{"id":"index","endpoint_name":"index","protocol":"http1","latency_ms":{"p0":1,"p100":1}}]}]},
        "scenarios":{"scenarios":[{"name":"load","duration":"600s",
            "workload":[{"id":"w0001","journey":"web.index","rps":10000}]}]},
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
    let grouped = client.call("events.query", json!({"root":1}));
    assert_eq!(grouped["result"]["code"], 0);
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
        "scene":{"actors":[{"id":"api","name":"api","workers":8,
            "routes":[{"id":"get","endpoint_name":"get","protocol":"http1","latency_ms":{"p0":1,"p100":1}}]}]},
        "scenarios":{"scenarios":[{"name":"load","duration":"5ms",
            "workload":[{"id":"w0001","journey":"api.get","rps":1000}]}]}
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
fn execution_plan_and_saturation_match_the_cli_over_stdio() {
    let (scene, scenarios) = fanout_fixture::star(3, 10, 4);
    for yaml in [false, true] {
        let mut client = Client::new(yaml);
        let mut input =
            json!({"scene":scene, "scenarios":scenarios, "invariants":{"invariants":[]}});
        let mut check = input.clone();
        check["explain"] = json!(true);
        let plan = client.call("model.validate", check);
        assert_eq!(plan["result"]["code"], 0, "{plan}");
        let mut cli = Command::new(env!("CARGO_BIN_EXE_rlab"));
        let dir = std::env::temp_dir().join(format!("rlab-stdio-star-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        for doc in ["scene", "scenarios", "invariants"] {
            let path = dir.join(doc);
            std::fs::write(&path, input[doc].to_string()).unwrap();
        }
        let out = cli
            .current_dir(&dir)
            .args(["run", "scene", "scenarios", "invariants", "--json"])
            .output()
            .unwrap();
        std::fs::remove_dir_all(dir).unwrap();
        assert_eq!(out.status.code(), Some(1));
        let expected: Value = serde_json::from_slice(&out.stdout).unwrap();
        let result = client.call("experiment.run", input.clone());
        assert_eq!(result["result"]["data"], expected);
        input["executor"] = json!("reference");
        assert!(client.call("experiment.run", input)["error"].is_object());
        client.finish();
    }
}

#[test]
fn filter_a_detailed_recording_by_request_before_paging() {
    let mut client = Client::new(false);
    let path = std::env::temp_dir().join(format!("rlab-request-{}.rlab", std::process::id()));
    let mut input = study();

    input["record"] = json!(path);
    let run = client.call("experiment.run", input);
    assert_eq!(run["result"]["code"], 1);
    let opened = client.call("recording.open", json!({"path":path}));
    assert_eq!(opened["result"]["code"], 0);
    let first = client.call("events.query", json!({"failures_only":true,"limit":1}));
    let control = client.call("events.query", json!({"limit":1}));
    assert_eq!(control["result"]["data"]["events"][0]["kind"], "start");
    let root = first["result"]["data"]["events"][0]["root"]
        .as_u64()
        .expect("first failed request");
    let query = |offset| json!({"root":root,"offset":offset,"limit":2});
    let head = client.call("events.query", query(0));
    let tail = client.call("events.query", query(2));
    let full = client.call("events.query", json!({"root":root}));
    let rows = full["result"]["data"]["events"].as_array().unwrap();
    assert!(rows.len() >= 4);
    assert!(rows.iter().all(|e| e["root"] == root));
    assert_eq!(head["result"]["data"]["events"], json!(rows[..2]));
    assert_eq!(tail["result"]["data"]["events"], json!(rows[2..4]));
    assert_eq!(
        client.call("events.query", json!({"root":u64::MAX}))["result"]["data"]["events"],
        json!([])
    );
    client.finish();
    std::fs::remove_file(path).unwrap();
}

#[test]
fn yaml_and_json_keep_the_same_exact_percentile() {
    for yaml in [true, false] {
        let mut client = Client::new(yaml);
        for (rank, valid) in [("0.0000000001", true), ("100.00000000000000001", false)] {
            let frame=r#"{"jsonrpc":"2.0","id":"c","method":"model.validate","params":{"scene":"scene.yaml","scenarios":"control.yaml","invariants":{"invariants":[{"name":"rank","metric":"latency","target":"checkout.submit","percentile":RANK,"max":"1s","window":"1s"}]}}}"#.replace("RANK",rank);
            let reply = if yaml {
                client.send(&format!("---\n{frame}\n..."));
                client.receive_yaml()
            } else {
                client.send(&frame);
                client.receive()
            };
            assert_eq!(reply["result"]["code"] == 0, valid, "{reply}");
            if !valid {
                assert_eq!(reply["error"]["code"], -32602, "{reply}");
                assert!(
                    reply["error"]["message"].as_str().unwrap().contains(rank),
                    "{reply}"
                );
            }
        }
        client.finish();
    }
}

#[test]
fn three_hour_timeout_is_identical_in_json_and_yaml() {
    let frame = r#"{"jsonrpc":"2.0","id":"c","method":"experiment.run","params":{"scene":{"actors":[{"id":"s","name":"s","workers":1000,"routes":[{"id":"q","endpoint_name":"q","protocol":"http1","latency_ms":{"p0":10800000.000000001,"p100":10800000.000000001}}]}]},"scenarios":{"scenarios":[{"name":"test","duration":"1s","workload":[{"id":"source","journey":"s.q","rps":100,"timeout_ms":10800000.000000002}]}]},"invariants":{"invariants":[]}}}"#;
    for yaml in [true, false] {
        let mut client = Client::new(yaml);
        for (f, ok) in [
            (frame.to_owned(), true),
            (
                frame.replace("10800000.000000001", "10800000.0000000001"),
                false,
            ),
        ] {
            let r = if yaml {
                client.send(&format!("---\n{f}\n..."));
                client.receive_yaml()
            } else {
                client.send(&f);
                client.receive()
            };
            if ok {
                assert_eq!(r["result"]["code"], 0, "{r}");
                assert_eq!(r["result"]["data"][0]["failed_requests"], 0, "{r}");
            } else {
                assert!(r.to_string().contains("decimal"), "{r}");
            }
        }
        client.finish();
    }
}
