//! Application entry points. Both front doors dispatch here. Paths are local
//! to the rlab process. An object in place of an input path is an inline file.
use crate::{
    calibration::Scope,
    capability::CATALOG,
    experiment, input,
    invariant::{self, Rules},
    observation::Observer,
    presentation, query,
    recording::{self, Inputs, Reader, Writer},
    world,
};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::{
    io::Read,
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
};
use world::fanout;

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
        self.tick_ms.store(t / input::MS, Ordering::Relaxed);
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
pub(crate) fn recording_scope(r: &Reader) -> Result<Option<Scope>, String> {
    // Only partial recordings require looking up the selected run in the
    // full study. A route without any configured traffic can lack a fit.
    let s = r.scenario();
    if s.timing
        .as_ref()
        .is_some_and(|fit| s.workload.iter().any(|w| !fit.covers(w.entry)))
    {
        let report = r.report()?;
        let scope = report.calibration.as_ref().and_then(|e| e.scope(&r.model));
        if scope.is_none() {
            return Err("missing traffic scope for a partial recording".into());
        }
        return Ok(scope);
    }
    Ok(None)
}

pub(crate) fn scoped(mut value: Value, scope: Option<Scope>) -> Value {
    if let Some(scope) = scope {
        if let Some(routes) = value.get_mut("routes") {
            for name in &scope.omitted_names {
                if let Some(row) = routes.get_mut(name) {
                    row["omitted"] = json!(true);
                }
            }
        }
        value["scope"] = json!(scope);
    }
    value
}

fn final_report(report: &world::Report, model: &input::Model) -> Value {
    scoped(
        json!(report),
        report.calibration.as_ref().and_then(|e| e.scope(model)),
    )
}

fn snapshot(mut report: world::Report, model: &input::Model, scope: Option<Scope>) -> Value {
    if let Some(scope) = &scope {
        scope.qualify_snapshot(model, &mut report);
    }
    scoped(json!(report), scope)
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
/// Only the wire projection uses display units. Checkpoints, fits and the
/// comparison loop keep the original integer timestamps.
pub fn display_time(t: u64) -> Value {
    display_duration(u128::from(t))
}
fn display_duration(t: u128) -> Value {
    let unit = u128::from(input::MS);
    if t.is_multiple_of(unit) {
        return json!(t / unit);
    }
    Value::Number(input::ms(t).parse().expect("decimal timestamp"))
}
// Only schema fields carry units. Never rewrite a user-supplied label.
fn clock_field(key: &str) -> bool {
    matches!(
        key,
        "acquire_timeout_ps"
            | "at_capacity_ps"
            | "budget_before_ps"
            | "bucket_ps"
            | "burst_gap_ps"
            | "caller_done_ps"
            | "cancel_at_ps"
            | "cancel_ps"
            | "checkpoint_ps"
            | "delay_ps"
            | "detached_ps"
            | "dns_ttl_ps"
            | "dns_until_ps"
            | "duration_ps"
            | "elapsed_ps"
            | "end_ps"
            | "expires_at_ps"
            | "extra_ps"
            | "first_at_capacity_ps"
            | "first_peak_ps"
            | "first_ps"
            | "first_touch_ps"
            | "floor_ps"
            | "from_ps"
            | "idle_timeout_ps"
            | "initial_delay_ps"
            | "last_ps"
            | "latency_ps"
            | "max_delay_ps"
            | "max_lifetime_ps"
            | "maximum_hold_ps"
            | "measured_ps"
            | "network_ps"
            | "occupancy_ps"
            | "operation_ps"
            | "p99_ps"
            | "receiver_expires_at_ps"
            | "required_floor_ps"
            | "start_ps"
            | "tick_ps"
            | "timeout_ps"
            | "to_ps"
            | "upper_ps"
            | "window_end_ps"
            | "window_ps"
    )
}
fn project_time(v: &mut Value) {
    match v {
        Value::Array(a) => a.iter_mut().for_each(project_time),
        Value::Object(map) => {
            let mut replace = vec![];
            for (k, v) in map.iter_mut() {
                if clock_field(k)
                    && let Some(name) = k.strip_suffix("_ps")
                    && (v.is_number()
                        || v.is_null()
                        || (k == "p99_ps" && v.get("before").is_some()))
                {
                    fn convert(t: &mut Value) {
                        if let Value::Number(n) = t
                            && let Some(ps) = n.as_u128()
                        {
                            *t = display_duration(ps);
                        } else if let Some(ps) = t.as_f64() {
                            *t = json!(ps / input::MS as f64);
                        }
                    }
                    if let Some(o) = v.as_object_mut() {
                        o.values_mut().for_each(convert)
                    } else {
                        convert(v);
                    }
                    replace.push((k.clone(), format!("{name}_ms")));
                } else if !matches!(
                    k.as_str(),
                    "peak_connections"
                        | "pinned"
                        | "blocked_calls"
                        | "idle_by_replica"
                        | "outstanding_by_replica"
                        | "reasons"
                        | "replicas"
                        | "counts"
                        | "unknown_runs"
                        | "by_invariant"
                        | "histogram"
                ) || !v
                    .as_object()
                    .is_some_and(|o| o.values().all(|v| v.is_number() || v.is_string()))
                {
                    project_time(v);
                }
            }
            for (old, new) in replace {
                let t = map.remove(&old).unwrap();
                map.insert(new, t);
            }
        }
        _ => {}
    }
}
fn time(p: &mut Value, key: &str) -> Result<Option<u64>, String> {
    let Some(value) = take::<Value>(p, key)? else {
        return Ok(None);
    };
    let ps = match value {
        Value::Number(n) => input::timing::decimal(&n.to_string(), input::MS),
        Value::String(t) => input::duration_ps(&t),
        _ => Err("expected a duration".into()),
    }
    .map_err(|e| format!("{key}: {e}"))?;
    Ok(Some(ps))
}
fn filter(mut p: Value) -> Result<Value, String> {
    for prefix in ["from", "to", "bucket"] {
        let ps = format!("{prefix}_ps");
        if p.get(&ps).is_some() {
            return Err(format!("unknown option {ps}"));
        }
        if let Some(t) = time(&mut p, &format!("{prefix}_ms"))? {
            p[ps] = json!(t);
        }
    }
    Ok(p)
}

impl Session {
    pub fn execute(&mut self, method: &str, p: Value, c: &Control) -> Result<Reply, String> {
        let mut result = self.raw(method, p, c)?;
        project_time(&mut result.data);
        Ok(result)
    }
    pub fn raw(&mut self, method: &str, mut p: Value, c: &Control) -> Result<Reply, String> {
        match method {
            "system.schema" => {
                done(&p)?;
                ok(json!(crate::capability::schema()))
            }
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
                        // Frozen schedules are private replay state. The original
                        // documents and run identity are the portable inputs.
                        let mut inputs = json!(r.inputs);
                        inputs.as_object_mut().unwrap().remove("timing");
                        ok(inputs)
                    }
                    "recording.report" => {
                        done(&p)?;
                        ok(Value::Array(vec![final_report(&r.report()?, &r.model)]))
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
                    "metrics.query" => ok(query::series(r, &decode(filter(p)?)?)?),
                    "events.query" => ok(query::events(r, &decode(filter(p)?)?)?),
                    "request.inspect" => ok(scoped(
                        query::inspect_request(r, decode(p)?, |t| c.tick(t))?,
                        recording_scope(r)?,
                    )),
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
                        let at = time(&mut p, "at_ms")?.ok_or("at_ms required")?;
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
                        ok(Value::Array(vec![snapshot(
                            report,
                            &r.model,
                            recording_scope(r)?,
                        )]))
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
    width: u64,
    period: u64,
}
impl Recording {
    fn parse(p: &mut Value) -> Result<Option<Self>, String> {
        let path = take(p, "record")?;
        let Some(path) = path else { return Ok(None) };
        let width = time(p, "bucket_ms")?.unwrap_or(input::SECOND);
        let period = time(p, "checkpoint_ms")?.unwrap_or(input::SECOND);
        if width == 0 || period == 0 {
            return Err("positive checkpoint and bucket intervals required".into());
        }
        Ok(Some(Self {
            path,
            width,
            period,
        }))
    }
}
struct Study {
    baseline_scene: Option<String>,
    run_id: Option<String>,
    calibration: Option<crate::calibration::Study>,
    work: crate::calibration::Work,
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
    fn baseline(&self, m: &input::Model) -> Result<(input::Model, Rules), String> {
        let base = if let Some(scene) = &self.baseline_scene {
            let fixed =
                experiment::resolve(scene, &[]).map_err(|e| format!("baseline_scene: {e}"))?;
            input::compile_baseline(&fixed, &self.scenarios, m, false)?
        } else {
            m.clone()
        };
        let rules = Rules::parse(&base, &self.invariants)
            .map_err(|e| format!("baseline invariants: {e}"))?;
        Ok((base, rules))
    }
    fn record(
        &self,
        rec: &Recording,
        resolved: &str,
        m: &input::Model,
        rules: &Rules,
        selected: &crate::calibration::Selection,
        c: &Control,
    ) -> Result<(), String> {
        let s = selected.scenario.as_ref().ok_or("no selected simulation")?;
        let inputs = Inputs {
            pattern: s.pattern,
            seed: s.seed,
            burst_gap_ps: s.burst_gap_ps,
            baseline_scene: self.baseline_scene.clone(),
            timing: s.timing.clone(),
            scene: self.scene.clone(),
            resolved: resolved.into(),
            scenarios: self.scenarios.clone(),
            invariants: self.invariants.clone(),
            scenario: s.name.clone(),
        };
        let mut w = Writer::create(&rec.path, &inputs, s, rec.width, rec.period)?;
        let mut o = Observer::new(m, 0, rec.width, true, true)?;
        o.checkpoint_ps = Some(rec.period);
        let replayed = world::execute(m, s, rules, None, None, Some(&mut o), |k, o| {
            c.tick(k.now)?;
            w.before(m, k, o.unwrap())
        })?;
        c.tick(replayed.tick_ps)?;
        selected.verify(&replayed)?;
        w.finish(m, &mut o, &selected.report)
    }
    fn evaluate(
        &mut self,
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
        // Reuse an explicit original across a sweep. A range alone supplies
        // no reference measurements for the other deployments.
        if self.calibration.is_none() || self.baseline_scene.is_none() {
            let (base, base_rules) = self.baseline(&m)?;
            if !validate {
                self.calibration = Some(crate::calibration::Study::new(
                    base,
                    base_rules,
                    self.baseline_scene.is_some(),
                ));
            }
        }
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
                    row["execution"] =
                        match crate::calibration::Study::preflight(&m, s).and_then(|planned| {
                            fanout::compile(&m, &planned, &rules)
                                .map(|_| ())
                                .map_err(str::to_owned)
                        }) {
                            Ok(_) => json!({"summary":"fanout","recording":"reference"}),
                            Err(why) => {
                                json!({"summary":"reference","recording":"reference","reason":why})
                            }
                        };
                }
                rows.push(row);
                continue;
            }
            let selected = self.calibration.as_mut().unwrap().select(
                &m,
                s,
                &rules,
                self.run_id.as_deref(),
                &mut self.work,
                |t| c.tick(t),
            )?;
            if let Some(at) = at {
                let replay = selected
                    .scenario
                    .as_ref()
                    .ok_or_else(|| selected.report.findings.insufficient.join(". "))?;
                let report = world::execute(&m, replay, &rules, Some(at), None, None, |k, _| {
                    c.tick(k.now)
                })?;
                let scope = selected
                    .report
                    .calibration
                    .as_ref()
                    .and_then(|e| e.scope(&m));
                rows.push(snapshot(report, &m, scope));
                continue;
            }
            if let Some(rec) = rec
                && selected.scenario.is_some()
            {
                self.record(rec, resolved, &m, &rules, &selected, c)?;
            }
            let report = selected.report;
            keys = report.findings.check_limit(keys)?;
            if !report.findings.violations.is_empty()
                || report
                    .calibration
                    .as_ref()
                    .is_some_and(|e| e.violations_observed)
            {
                code = 1;
            } else if code == 0 && !report.findings.insufficient.is_empty() {
                code = 3;
            }
            rows.push(final_report(&report, &m));
        }
        Ok(Reply {
            code,
            data: Value::Array(rows),
        })
    }
}
fn experiment_request(method: &str, mut p: Value, c: &Control) -> Result<Reply, String> {
    let mut study = Study {
        run_id: if matches!(method, "simulation.replay" | "experiment.run") {
            take(&mut p, "run_id")?
        } else {
            None
        },
        baseline_scene: if p.get("baseline_scene").is_some() {
            Some(document(&mut p, "baseline_scene")?)
        } else {
            None
        },
        calibration: Default::default(),
        work: Default::default(),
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
            study.baseline(&m)?;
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
                    && row["reports"][0]["calibration"]["selected_run"].is_number()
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
        Some(time(&mut p, "at_ms")?.ok_or("at_ms required")?)
    } else {
        None
    };
    done(&p)?;
    c.total.store(1, Ordering::Relaxed);
    let response = study.evaluate(&scene, method == "model.validate", at, rec.as_ref(), c)?;
    c.completed.store(1, Ordering::Relaxed);
    Ok(response)
}

/// JSON flow style is a subset of YAML 1.2. Emit exact numeric lexemes
/// without exposing serde_json's private arbitrary-precision encoding.
pub(crate) fn yaml(data: &Value) -> Result<String, String> {
    serde_json::to_string_pretty(data)
        .map(|s| format!("{s}\n"))
        .map_err(|e| e.to_string())
}
