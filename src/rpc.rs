//! Local JSON-RPC 2.0 transport. Only this module owns the framing, request
//! IDs and asynchronous handles. The CLI and RPC use the same commands.
use crate::api::{Control, Reply, Session};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    io::{self, BufRead, Read, Write},
    sync::{Arc, atomic::Ordering},
    thread::{self, JoinHandle},
};

const LIMIT: usize = 16 * 1024 * 1024;

#[derive(Serialize)]
struct Error {
    code: i32,
    message: String,
}
impl Error {
    fn new(code: i32, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
    fn execution(message: String) -> Self {
        let code = if message == "cancelled" {
            -32004
        } else if message.starts_with("unknown method") {
            -32601
        } else {
            -32602
        };
        Self { code, message }
    }
    fn response(self, id: Value) -> Value {
        json!({"jsonrpc":"2.0","id":id,"error":self})
    }
}

struct Job {
    id: u64,
    control: Arc<Control>,
    worker: JoinHandle<Result<Reply, String>>,
}
impl Job {
    fn status(&self) -> Reply {
        let c = &self.control;
        let state = if self.worker.is_finished() {
            "finished"
        } else if c.cancel.load(Ordering::Acquire) {
            "cancelling"
        } else {
            "running"
        };
        Reply {
            code: 0,
            data: json!({"job":self.id,"state":state,
            "tick_ms":c.tick_ms.load(Ordering::Relaxed),
            "completed":c.completed.load(Ordering::Relaxed),
            "total":c.total.load(Ordering::Relaxed)}),
        }
    }
}

#[derive(Default)]
struct Server {
    session: Session,
    serial: u64,
    job: Option<Job>,
}
impl Drop for Server {
    fn drop(&mut self) {
        if let Some(job) = self.job.take() {
            job.control.cancel.store(true, Ordering::Release);
            let _ = job.worker.join();
        }
    }
}

impl Server {
    fn start(&mut self, method: String, params: Value) -> Result<Reply, Error> {
        let id = self.serial + 1;
        let control = Arc::new(Control::default());
        let child = Arc::clone(&control);
        let worker = thread::Builder::new()
            .name("rlab-experiment".into())
            .spawn(move || Session::default().execute(&method, params, &child))
            .map_err(|e| Error::new(-32603, e.to_string()))?;
        self.serial = id;
        let job = Job {
            id,
            control,
            worker,
        };
        let response = job.status();
        self.job = Some(job);
        Ok(response)
    }

    fn control(&mut self, method: &str, params: &Value) -> Result<Reply, Error> {
        let wait = method == "job.result" && params["wait"] == true;
        if params.as_object().unwrap().keys().any(|k| {
            k != "job" && !(k == "wait" && method == "job.result" && params["wait"].is_boolean())
        }) {
            return Err(Error::new(-32602, "unexpected job option"));
        }
        let id = params["job"]
            .as_u64()
            .ok_or_else(|| Error::new(-32602, "expected numeric job ID"))?;
        let job = self
            .job
            .as_ref()
            .filter(|j| j.id == id)
            .ok_or_else(|| Error::new(-32002, "unknown job"))?;
        match method {
            "job.result" => {
                if !wait && !job.worker.is_finished() {
                    return Err(Error::new(-32003, "job still running"));
                }
                self.job
                    .take()
                    .unwrap()
                    .worker
                    .join()
                    .map_err(|_| Error::new(-32603, "experiment worker failed"))?
                    .map_err(Error::execution)
            }
            "job.cancel" | "experiment.cancel" => {
                job.control.cancel.store(true, Ordering::Release);
                Ok(job.status())
            }
            _ => Ok(job.status()),
        }
    }

    fn execute(
        &mut self,
        method: &str,
        mut params: Value,
        notification: bool,
    ) -> Result<Reply, Error> {
        let args = params
            .as_object_mut()
            .ok_or_else(|| Error::new(-32602, "expected named parameters"))?;
        match method {
            "job.result"
            | "job.status"
            | "job.cancel"
            | "experiment.cancel"
            | "experiment.progress" => {
                if method == "job.result" && notification {
                    return Err(Error::new(-32600, "result needs id"));
                }
                return self.control(method, &params);
            }
            "experiment.run" | "experiment.explore" => {
                if self.job.is_some() {
                    return Err(Error::new(
                        -32001,
                        "collect the current job before starting another",
                    ));
                }
                if let Some(flag) = args.remove("async") {
                    let background = flag
                        .as_bool()
                        .ok_or_else(|| Error::new(-32602, "async must be boolean"))?;
                    if background {
                        if notification {
                            return Err(Error::new(-32600, "background experiment needs id"));
                        }
                        return self.start(method.to_string(), params);
                    }
                }
            }
            _ => (),
        }
        self.session
            .execute(method, params, &Control::default())
            .map_err(Error::execution)
    }

    fn request(&mut self, mut request: Value) -> Option<Value> {
        let id = request.get("id").cloned();
        if request["jsonrpc"] != "2.0"
            || !request["method"].is_string()
            || matches!(
                id,
                Some(Value::Array(_) | Value::Object(_) | Value::Bool(_))
            )
        {
            return Some(Error::new(-32600, "invalid request").response(Value::Null));
        }
        let params = request
            .as_object_mut()
            .unwrap()
            .remove("params")
            .unwrap_or_else(|| json!({}));
        let result = self.execute(request["method"].as_str().unwrap(), params, id.is_none());
        let id = id?;
        Some(match result {
            Ok(Reply { code, data }) => {
                let mut envelope = json!({"jsonrpc":"2.0","id":id,"result":{"code":code}});
                envelope["result"]["data"] = data;
                envelope
            }
            Err(e) => e.response(id),
        })
    }

    fn respond(&mut self, frame: Value) -> Option<Value> {
        if let Value::Array(requests) = frame {
            if !(1..=16).contains(&requests.len()) {
                return Some(
                    Error::new(-32600, "batch requires 1..16 requests").response(Value::Null),
                );
            }
            let mut replies = vec![];
            let mut bytes = 0;
            for request in requests {
                if bytes > 64 * 1024 * 1024 {
                    if let Some(id) = request.get("id") {
                        replies.push(
                            Error::new(-32005, "batch response budget exhausted")
                                .response(id.clone()),
                        );
                    }
                    continue;
                }
                if let Some(reply) = self.request(request) {
                    bytes += reply.to_string().len();
                    replies.push(reply);
                }
            }
            (!replies.is_empty()).then_some(Value::Array(replies))
        } else {
            self.request(frame)
        }
    }
}

// Frame first and deserialize second. A malformed document consumes exactly
// one frame. Oversized lines are drained without retaining their remaining bytes.
fn read_frame(reader: &mut impl BufRead, yaml: bool) -> io::Result<Option<Result<Value, Error>>> {
    let invalid = |message: &str| Ok(Some(Err(Error::new(-32700, message))));
    let mut buffer = Vec::new();
    let mut started = false;
    let mut oversized = false;
    loop {
        let mut line = Vec::new();
        let n = reader
            .by_ref()
            .take((LIMIT + 1) as u64)
            .read_until(b'\n', &mut line)?;
        if n == 0 {
            if started {
                return invalid("expected YAML end marker ...");
            }
            return Ok(None);
        }
        if n > LIMIT {
            if !line.ends_with(b"\n") {
                reader.skip_until(b'\n')?;
            }
            if !yaml || !started {
                return invalid("request exceeds 16 MiB");
            }
            oversized = true;
            continue;
        }
        let marker = line.strip_suffix(b"\n").unwrap_or(&line);
        let marker = marker.strip_suffix(b"\r").unwrap_or(marker);
        if !started && marker.is_empty() {
            continue;
        }
        if !yaml {
            buffer = line;
            break;
        }
        if !started {
            if marker != b"---" {
                return invalid("expected YAML start marker ---");
            }
            started = true;
        } else if marker == b"..." {
            if oversized {
                return invalid("request exceeds 16 MiB");
            }
            break;
        } else if buffer.len() + n > LIMIT {
            oversized = true
        } else if !oversized {
            buffer.extend_from_slice(&line);
        }
    }
    // serde_yaml_ng::Value preserves duplicate-key rejection even when the
    // selected syntax is JSON. Do this before converting nested model inputs.
    let parsed: Result<serde_yaml_ng::Value, String> = if yaml {
        serde_yaml_ng::from_slice(&buffer).map_err(|e| e.to_string())
    } else {
        // Preserve exact JSON number lexemes after checking duplicates.
        let checked = serde_yaml_ng::from_slice::<serde_yaml_ng::Value>(&buffer);
        return Ok(Some(
            checked
                .map_err(|e| Error::new(-32700, e.to_string()))
                .and_then(|_| {
                    serde_json::from_slice(&buffer).map_err(|e| Error::new(-32700, e.to_string()))
                }),
        ));
    };
    Ok(Some(
        parsed
            .and_then(|doc| to_json(doc, &buffer))
            .map_err(|e| Error::new(-32700, e)),
    ))
}

fn to_json(mut doc: serde_yaml_ng::Value, source: &[u8]) -> Result<Value, String> {
    use serde_yaml_ng::Value as Yaml;
    let mut stack = vec![&doc];
    while let Some(node) = stack.pop() {
        match node {
            Yaml::Tagged(_) => return Err("YAML tags are unsupported".into()),
            Yaml::Mapping(map) => {
                if map.keys().any(|key| !key.is_string()) {
                    return Err("expected string keys".into());
                }
                stack.extend(map.values());
            }
            Yaml::Sequence(items) => stack.extend(items),
            Yaml::Number(n) if !n.as_f64().is_some_and(f64::is_finite) => {
                return Err("expected finite numbers".into());
            }
            _ => (),
        }
    }
    // A validated YAML tree distinguishes quoted strings from numbers.
    // Recover each decimal token before serializing inline model documents.
    let mut result = serde_json::to_value(&doc).map_err(|e| e.to_string())?;
    crate::input::decimals::preserve(
        std::str::from_utf8(source).map_err(|e| e.to_string())?,
        &mut doc,
    )?;
    fn restore(original: &Yaml, result: &mut Value) -> Result<(), String> {
        match (original, result) {
            (Yaml::Mapping(m), Value::Object(o)) => {
                for (k, v) in m {
                    let key = k.as_str().ok_or("expected string key")?;
                    restore(v, o.get_mut(key).ok_or("inconsistent YAML key")?)?;
                }
            }
            (Yaml::Sequence(s), Value::Array(a)) => {
                for (v, w) in s.iter().zip(a) {
                    restore(v, w)?;
                }
            }
            (Yaml::String(t), Value::Number(n)) => {
                *n = t.parse().map_err(|_| format!("invalid decimal {t}"))?;
            }
            _ => {}
        }
        Ok(())
    }
    restore(&doc, &mut result)?;
    Ok(result)
}

pub fn serve(yaml: bool) -> Result<(), String> {
    let mut server = Server::default();
    let mut reader = io::stdin().lock();
    let mut writer = io::stdout().lock();
    while let Some(frame) = read_frame(&mut reader, yaml).map_err(|e| e.to_string())? {
        let reply = match frame {
            Ok(request) => server.respond(request),
            Err(error) => Some(error.response(Value::Null)),
        };
        let Some(reply) = reply else { continue };
        if yaml {
            let document = crate::api::yaml(&reply)?;
            writeln!(writer, "---\n{document}...").map_err(|e| e.to_string())?;
        } else {
            serde_json::to_writer(&mut writer, &reply).map_err(|e| e.to_string())?;
            writeln!(writer).map_err(|e| e.to_string())?;
        }
        writer.flush().map_err(|e| e.to_string())?;
    }
    Ok(())
}
