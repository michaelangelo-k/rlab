//! Application entry points. Both front doors dispatch here. Paths are local
//! to the rlab process. An object in place of an input path is an inline file.
use crate::{
    capability::CATALOG,
    experiment, input,
    invariant::{self, Rules},
    observation::Observer,
    presentation, query,
    recording::{self, Inputs, Mode, Reader, Writer},
    world,
};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::{
    io::Read,
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
};
use world::fanout::{self, Executor};

#[derive(Default)]
pub struct Control {
    pub resume: AtomicU64,
    pub ticks: AtomicU64,
    pub cancel: AtomicBool,
    pub tick_ms: AtomicU64,
    pub completed: AtomicU64,
    pub total: AtomicU64,
}
impl Control {
    fn tick(&self, t: u64) -> Result<(), String> {
        if self.cancel.load(Ordering::Acquire) {
            return Err("cancelled".into());
        }
        self.tick_ms.store(t, Ordering::Relaxed);
        Ok(())
    }
}
pub struct Reply {
    pub code: u8,
    pub data: Value,
}
fn ok(data: Value) -> Result<Reply, String> {
    Ok(Reply { code: 0, data })
}
fn decode<T: DeserializeOwned>(v: Value) -> Result<T, String> {
    serde_json::from_value(v).map_err(|e| e.to_string())
}
fn take<T: DeserializeOwned>(v: &mut Value, key: &str) -> Result<Option<T>, String> {
    v.as_object_mut()
        .ok_or("expected named parameters")?
        .remove(key)
        .map(|value| decode(value).map_err(|e| format!("{key}: {e}")))
        .transpose()
}
fn required<T: DeserializeOwned>(v: &mut Value, key: &str) -> Result<T, String> {
    take(v, key)?.ok_or_else(|| format!("{key} required"))
}
fn done(v: &Value) -> Result<(), String> {
    if let Some(k) = v
        .as_object()
        .ok_or("expected named parameters")?
        .keys()
        .next()
    {
        return Err(format!("unknown option {k}"));
    }
    Ok(())
}
fn document(v: &mut Value, key: &str) -> Result<String, String> {
    match required::<Value>(v, key)? {
        Value::String(path) => {
            let mut s = String::new();
            std::fs::File::open(&path)
                .and_then(|f| f.take(4 * 1024 * 1024 + 1).read_to_string(&mut s))
                .map_err(|e| format!("{path}: {e}"))?;
            Ok(s)
        }
        doc @ Value::Object(_) => Ok(doc.to_string()),
        _ => Err(format!("{key} must be a file path or object")),
    }
}

#[derive(Default)]
pub struct Session {
    opened: Option<Reader>,
}
impl Session {
    pub fn execute(&mut self, method: &str, mut p: Value, c: &Control) -> Result<Reply, String> {
        match method {
            "system.version" => {
                done(&p)?;
                ok(json!({"engine": recording::ENGINE}))
            }
            "system.capabilities" => {
                let group = take::<String>(&mut p, "group")?;
                done(&p)?;
                let caps: std::collections::BTreeMap<_, _> = CATALOG
                    .iter()
                    .copied()
                    .filter(|(k, _)| group.as_deref().is_none_or(|s| s == *k))
                    .collect();
                if caps.is_empty() {
                    return Err("unknown capability type. Run rlab capabilities".into());
                }
                ok(json!(caps))
            }
            "metrics.list" => {
                done(&p)?;
                ok(query::metrics())
            }
            "model.describe" => {
                let mut scene = document(&mut p, "scene")?;
                let scenarios = document(&mut p, "scenarios")?;
                if let Some(replicas) = take::<Vec<String>>(&mut p, "replicas")? {
                    scene = experiment::resolve(&scene, &replicas)?;
                }
                let scenario = take::<String>(&mut p, "scenario")?;
                let journey = take::<String>(&mut p, "journey")?;
                let service = take::<String>(&mut p, "service")?;
                let expand = take(&mut p, "expand_replicas")?.unwrap_or(false);
                let pools = take(&mut p, "include_pools")?.unwrap_or(false);
                done(&p)?;
                ok(presentation::describe(
                    &scene,
                    &scenarios,
                    scenario.as_deref(),
                    journey.as_deref(),
                    service.as_deref(),
                    expand,
                    pools,
                )?)
            }
            "experiment.plan" | "experiment.explore" | "experiment.run" | "simulation.replay"
            | "model.validate" => experiment_request(method, p, c),
            "recording.open"
            | "recording.metadata"
            | "recording.inputs"
            | "recording.report"
            | "recording.close"
            | "recording.describe"
            | "metrics.query"
            | "events.query"
            | "request.inspect"
            | "invariants.results"
            | "simulation.inspect"
            | "experiments.compare" => {
                if method == "recording.close" {
                    done(&p)?;
                    self.opened = None;
                    return ok(json!({"closed":true}));
                }
                let path = take::<String>(&mut p, "path")?;
                if method == "recording.open" {
                    done(&p)?;
                    let r = Reader::open(&path.ok_or("path required")?)?;
                    let data = json!(r.meta);
                    self.opened = Some(r);
                    return ok(data);
                }
                let reader = path.as_deref().map(Reader::open).transpose()?;
                let r = reader
                    .as_ref()
                    .or(self.opened.as_ref())
                    .ok_or("specify path or use recording.open")?;
                match method {
                    "recording.metadata" => {
                        done(&p)?;
                        ok(json!(r.meta))
                    }
                    "recording.inputs" => {
                        done(&p)?;
                        ok(json!(r.inputs))
                    }
                    "recording.report" => {
                        done(&p)?;
                        ok(json!([r.report()?]))
                    }
                    "recording.describe" => {
                        let journey = take::<String>(&mut p, "journey")?;
                        let service = take::<String>(&mut p, "service")?;
                        let expand = take(&mut p, "expand_replicas")?.unwrap_or(false);
                        let pools = take(&mut p, "include_pools")?.unwrap_or(true);
                        done(&p)?;
                        ok(presentation::project(
                            &r.model,
                            None,
                            Some(&r.inputs.scenario),
                            journey.as_deref(),
                            service.as_deref(),
                            expand,
                            pools,
                        )?)
                    }
                    "metrics.query" => ok(query::series(r, &decode(p)?)?),
                    "events.query" => ok(query::events(r, &decode(p)?)?),
                    "request.inspect" => ok(query::inspect_request(r, decode(p)?, |t| c.tick(t))?),
                    "invariants.results" => {
                        done(&p)?;
                        ok(json!(r.report()?.findings))
                    }
                    "experiments.compare" => {
                        let other = required::<String>(&mut p, "other")?;
                        done(&p)?;
                        ok(query::compare(r, &Reader::open(&other)?)?)
                    }
                    "simulation.inspect" => {
                        let at = required(&mut p, "at_ms")?;
                        done(&p)?;
                        let state = r.checkpoint(at)?;
                        c.resume.store(state.now, Ordering::Relaxed);
                        let report = world::execute(
                            &r.model,
                            r.scenario(),
                            &r.rules,
                            Some(at),
                            Some(state),
                            None,
                            |k, _| {
                                c.ticks.fetch_add(1, Ordering::Relaxed);
                                c.tick(k.now)
                            },
                        )?;
                        ok(json!([report]))
                    }
                    _ => unreachable!(),
                }
            }
            _ => Err(format!("unknown method {method}")),
        }
    }
}

struct Recording {
    path: String,
    mode: Mode,
    width: u64,
    period: u64,
}
impl Recording {
    fn parse(p: &mut Value) -> Result<Option<Self>, String> {
        let path = take(p, "record")?;
        let mode = take::<Mode>(p, "mode")?.unwrap_or(if path.is_none() {
            Mode::Off
        } else {
            Mode::Replay
        });
        match (mode, path) {
            (Mode::Off, None) => Ok(None),
            (Mode::Off, _) => Err("--record conflicts with --mode off".into()),
            (_, None) => Err("recording mode needs --record".into()),
            (_, Some(path)) => {
                let width = take(p, "bucket_ms")?.unwrap_or(1000);
                let period = if mode == Mode::Metrics {
                    1000
                } else {
                    take(p, "checkpoint_ms")?.unwrap_or(1000)
                };
                if width == 0 || period == 0 {
                    return Err(
                        "positive checkpoint and bucket intervals with recording enabled required"
                            .into(),
                    );
                }
                Ok(Some(Self {
                    path,
                    mode,
                    width,
                    period,
                }))
            }
        }
    }
}
struct Study {
    baseline_scene: Option<String>,
    trial: Option<usize>,
    calibration: std::cell::OnceCell<crate::calibration::Study>,
    executor: Executor,
    explain: bool,
    scene: String,
    scenarios: String,
    invariants: String,
    scenario: Option<String>,
}
impl Study {
    fn model(&self, scene: &str) -> Result<(input::Model, Rules), String> {
        let m = input::parse(scene, &self.scenarios)?;
        let rules = Rules::parse(&m, &self.invariants).map_err(|e| format!("invariants: {e}"))?;
        if self
            .scenario
            .as_ref()
            .is_some_and(|id| !m.scenarios.iter().any(|s| s.name == *id))
        {
            return Err("unknown scenario".into());
        }
        Ok((m, rules))
    }
    fn prepare(&self, m: &input::Model, validate: bool, c: &Control) -> Result<(), String> {
        if self.calibration.get().is_some() {
            return Ok(());
        }
        if !m.routes.iter().any(|r| r.measurement.is_some()) {
            if self.baseline_scene.is_some() {
                return Err("baseline_scene requires latency_ms".into());
            }
            return Ok(());
        }
        let scene = experiment::lower_corner(self.baseline_scene.as_ref().unwrap_or(&self.scene))?;
        let base = input::compile(&scene, &self.scenarios, true)?;
        let rules = Rules::parse(&base, &self.invariants)
            .map_err(|e| format!("baseline invariants: {e}"))?;
        let study = crate::calibration::Study::prepare(base, rules, m, validate, |t| c.tick(t))?;
        let _ = self.calibration.set(study);
        Ok(())
    }
    fn evaluate(
        &self,
        resolved: &str,
        validate: bool,
        at: Option<u64>,
        rec: Option<&Recording>,
        c: &Control,
    ) -> Result<Reply, String> {
        let (m, rules) = self.model(resolved)?;
        let mut rows = vec![];
        let mut code = 0;
        let mut keys = 0;
        if rec.is_some() && self.scenario.is_none() && m.scenarios.len() != 1 {
            return Err("select one --scenario for a recording".into());
        }
        if let Some(record) = rec {
            recording::check_target(std::path::Path::new(&record.path))?;
        }
        let measured = m.routes.iter().any(|r| r.measurement.is_some());
        if measured && self.executor == Executor::Fanout {
            return Err(
                "fanout is ineligible: calibrated execution needs the reference scheduler".into(),
            );
        }
        if self.trial.is_some() && !measured {
            return Err("trial requires a calibrated simulation".into());
        }
        self.prepare(&m, validate, c)?;
        for s in &m.scenarios {
            if self.scenario.as_ref().is_some_and(|name| name != &s.name) {
                continue;
            }
            if validate {
                let f = invariant::static_checks(&m, s)?;
                keys = f.check_limit(keys)?;
                if !f.violations.is_empty() {
                    code = 1;
                }
                let mut row = json!({"scenario":s.name,"configuration":f});
                if self.explain {
                    row["execution"] = match fanout::compile(&m, s, &rules) {
                        Ok(_) => json!({"summary":"fanout","recording":"reference"}),
                        Err(why) => {
                            json!({"summary":"reference","recording":"reference","reason":why})
                        }
                    };
                }
                rows.push(row);
                continue;
            }
            let selected;
            let s = if let Some(study) = self.calibration.get() {
                match study.select(&m, s, &rules, self.trial, |t| c.tick(t))? {
                    crate::calibration::Selection::Run(s) => {
                        selected = s;
                        &selected
                    }
                    crate::calibration::Selection::Unfit(report) => {
                        if at.is_some() {
                            return Err(report.findings.insufficient.join(". "));
                        }
                        if !report.findings.violations.is_empty() {
                            code = 1;
                        } else if code == 0 {
                            code = 3;
                        }
                        rows.push(json!(report));
                        continue;
                    }
                }
            } else {
                s
            };
            let plan = if rec.is_some() || at.is_some() || self.executor == Executor::Reference {
                if self.executor == Executor::Fanout {
                    return Err("fanout requires a summary run without recording".into());
                }
                None
            } else {
                match fanout::compile(&m, s, &rules) {
                    Ok(plan) => Some(plan),
                    Err(reason) if self.executor == Executor::Fanout => {
                        return Err(format!("fanout is ineligible: {reason}"));
                    }
                    Err(_) => None,
                }
            };
            let report = if let Some(plan) = plan {
                plan.run(|t| c.tick(t))?
            } else if let Some(rec) = rec {
                let inputs = Inputs {
                    baseline_scene: self.baseline_scene.clone(),
                    timing: s.timing.clone(),
                    scene: self.scene.clone(),
                    resolved: resolved.into(),
                    scenarios: self.scenarios.clone(),
                    invariants: self.invariants.clone(),
                    scenario: s.name.clone(),
                };
                let mut w = Writer::create(&rec.path, &inputs, s, rec.mode, rec.width, rec.period)?;
                let mut o = Observer::new(&m, 0, rec.width, rec.mode == Mode::Detailed, true)?;
                let report = world::execute(&m, s, &rules, None, None, Some(&mut o), |k, o| {
                    c.tick(k.now)?;
                    w.before(&m, k, o.unwrap())
                })?;
                c.tick(report.tick_ms)?;
                w.finish(&m, &mut o, &report)?;
                report
            } else {
                world::execute(&m, s, &rules, at, None, None, |k, _| c.tick(k.now))?
            };
            keys = report.findings.check_limit(keys)?;
            if at.is_none() {
                if !report.findings.violations.is_empty() {
                    code = 1;
                } else if code == 0 && !report.findings.insufficient.is_empty() {
                    code = 3;
                }
            }
            rows.push(json!(report));
        }
        Ok(Reply {
            code,
            data: Value::Array(rows),
        })
    }
}
fn experiment_request(method: &str, mut p: Value, c: &Control) -> Result<Reply, String> {
    let study = Study {
        trial: if method == "simulation.replay" {
            take(&mut p, "trial")?
        } else {
            None
        },
        baseline_scene: if p.get("baseline_scene").is_some() {
            Some(document(&mut p, "baseline_scene")?)
        } else {
            None
        },
        calibration: Default::default(),
        executor: if method == "experiment.run" {
            take(&mut p, "executor")?.unwrap_or_default()
        } else {
            Executor::Auto
        },
        explain: method == "model.validate" && take(&mut p, "explain")?.unwrap_or(false),
        scene: document(&mut p, "scene")?,
        scenarios: document(&mut p, "scenarios")?,
        invariants: document(&mut p, "invariants")?,
        scenario: take(&mut p, "scenario")?,
    };
    let rec = if matches!(method, "experiment.run" | "experiment.explore") {
        Recording::parse(&mut p)?
    } else {
        None
    };
    if matches!(method, "experiment.plan" | "experiment.explore") {
        let options: experiment::Options = decode(p)?;
        let plan = experiment::plan(
            &study.scene,
            &study.scenarios,
            &options,
            study.scenario.as_deref(),
        )?;
        let (m, _) = study.model(&plan.validation_scene()?)?;
        if method == "experiment.plan" {
            study.prepare(&m, true, c)?;
            return ok(plan.summary());
        }
        if rec.is_some() && study.scenario.is_none() && m.scenarios.len() > 1 {
            return Err("select one --scenario for recording".into());
        }
        // Avoid publishing a partial sweep for a conflict visible at planning time.
        if let Some(rec) = &rec
            && plan.planned() <= options.budget as u64
        {
            for i in 0..plan.planned() {
                recording::check_target(std::path::Path::new(&format!("{}.{i}.rlab", rec.path)))?;
            }
        }
        c.total.store(plan.planned(), Ordering::Relaxed);
        let mut result = plan.explore(|index, _, scene| {
            c.tick(0)?;
            let target = rec.as_ref().map(|r| Recording {
                path: format!("{}.{index}.rlab", r.path),
                mode: r.mode,
                width: r.width,
                period: r.period,
            });
            let out = study.evaluate(scene, false, None, target.as_ref(), c);
            c.completed.fetch_add(1, Ordering::Relaxed);
            match out {
                Ok(r) => Ok(r.data),
                Err(e)
                    if [
                        "connection budget exhausted",
                        "simulation budget exhausted",
                        "frame scan budget exceeded",
                    ]
                    .iter()
                    .any(|prefix| e.starts_with(prefix)) =>
                {
                    Ok(json!({"error":e}))
                }
                Err(e) => Err(e),
            }
        })?;
        if let Some(rec) = rec {
            for row in result["configurations"].as_array_mut().unwrap() {
                if row.get("error").is_none()
                    && row["reports"][0]["calibration"]["models"]
                        .as_array()
                        .is_none_or(|a| !a.is_empty())
                {
                    row["recording"] = json!(format!("{}.{}.rlab", rec.path, row["index"]));
                }
            }
        }
        let code = match result["status"].as_str() {
            Some("passed") => 0,
            Some("failed") => 1,
            _ => 3,
        };
        return Ok(Reply { code, data: result });
    }
    let replicas = take::<Vec<String>>(&mut p, "replicas")?.unwrap_or_default();
    let scene = experiment::resolve(&study.scene, &replicas)?;
    let at = if method == "simulation.replay" {
        if study.scenario.is_none() {
            return Err("replay needs --scenario and --at".into());
        }
        Some(required(&mut p, "at_ms")?)
    } else {
        None
    };
    done(&p)?;
    c.total.store(1, Ordering::Relaxed);
    let response = study.evaluate(&scene, method == "model.validate", at, rec.as_ref(), c)?;
    c.completed.store(1, Ordering::Relaxed);
    Ok(response)
}
