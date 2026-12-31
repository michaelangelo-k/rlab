//! SQLite is a private container. The only public contracts are the queries.
//! The run is committed to a new sibling and linked into place on success.
use crate::{
    input::{self, Model, Scenario},
    invariant::Rules,
    observation::{Bucket, Event, Observer},
    world::{Kernel, Report},
};
use flate2::{Compression, read::ZlibDecoder, write::ZlibEncoder};
use rusqlite::{Connection, OpenFlags, params};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{BufWriter, Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

pub const ENGINE: &str = env!("CARGO_PKG_VERSION");
const APPLICATION_ID: i32 = i32::from_be_bytes(*b"RLP4");
const MAX_BLOCK: u64 = 256 * 1024 * 1024;
type Result<T> = std::result::Result<T, String>;
fn err(e: impl std::fmt::Display) -> String {
    format!("recording: {e}")
}

#[derive(Serialize, Deserialize)]
pub struct Inputs {
    pub pattern: crate::traffic::Pattern,
    #[serde(rename = "repetition")]
    pub seed: u64,
    pub burst_gap_ps: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub baseline_scene: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timing: Option<crate::calibration::Fit>,
    pub scene: String,
    pub resolved: String,
    pub scenarios: String,
    pub invariants: String,
    pub scenario: String,
}
impl Inputs {
    pub fn fingerprint(&self) -> String {
        let mut h = Sha256::new();
        h.update(
            serde_json::to_vec(&(self.pattern, self.seed, self.burst_gap_ps))
                .expect("serializable traffic pattern"),
        );
        for v in [
            &self.scene,
            &self.resolved,
            &self.scenarios,
            &self.invariants,
            &self.scenario,
        ] {
            h.update((v.len() as u64).to_le_bytes());
            h.update(v.as_bytes());
        }
        if let Some(b) = &self.baseline_scene {
            h.update((b.len() as u64).to_le_bytes());
            h.update(b.as_bytes());
        }
        if let Some(t) = &self.timing {
            h.update(serde_json::to_vec(t).expect("serializable frozen schedule"));
        }
        format!("{:x}", h.finalize())
    }
}
#[derive(Serialize, Deserialize)]
pub struct Metadata {
    pub engine: String,
    pub fingerprint: String,
    pub scenario: String,
    pub pattern: crate::traffic::Pattern,
    #[serde(rename = "repetition")]
    pub seed: u64,
    pub bucket_ps: u64,
    pub checkpoint_ps: u64,
    pub checkpoints: u64,
    pub duration_ps: u64,
    pub end_ps: u64,
    pub event_rows: u64,
    pub event_blocks: u64,
}

struct Temporary(PathBuf);
impl Drop for Temporary {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}
pub struct Writer {
    conn: Connection,
    temp: Temporary,
    path: PathBuf,
    meta: Metadata,
    bytes: u64,
}
fn digest(identity: &str, kind: &str, start: u64, end: u64, bytes: &[u8]) -> Vec<u8> {
    Sha256::new()
        .chain_update(ENGINE)
        .chain_update(if kind == "metadata" { "" } else { identity })
        .chain_update(kind)
        .chain_update(start.to_le_bytes())
        .chain_update(end.to_le_bytes())
        .chain_update(bytes)
        .finalize()
        .to_vec()
}
pub fn check_target(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(_) => Err(format!("recording already exists: {}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(err(e)),
    }
}
impl Writer {
    pub fn create(
        path: &str,
        inputs: &Inputs,
        s: &Scenario,
        width: u64,
        interval: u64,
    ) -> Result<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = Path::new(path);
        check_target(path)?;
        if interval == 0 || width == 0 {
            return Err(
                "positive checkpoint and bucket intervals with recording enabled required".into(),
            );
        }
        let temp = path.with_file_name(format!(
            ".rlab-{}-{}.tmp",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let mut options = fs::OpenOptions::new();
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        options
            .write(true)
            .create_new(true)
            .open(&temp)
            .map_err(err)?;
        let temp = Temporary(temp);
        let conn =
            Connection::open_with_flags(&temp.0, OpenFlags::SQLITE_OPEN_READ_WRITE).map_err(err)?;
        conn.execute_batch("PRAGMA journal_mode=DELETE;
        BEGIN IMMEDIATE;
        CREATE TABLE blocks(kind TEXT NOT NULL, start BLOB NOT NULL, end BLOB NOT NULL, checksum BLOB NOT NULL, payload BLOB NOT NULL, PRIMARY KEY(kind,start)) WITHOUT ROWID;").map_err(err)?;
        conn.pragma_update(None, "application_id", APPLICATION_ID)
            .map_err(err)?;
        let meta = Metadata {
            engine: ENGINE.into(),
            fingerprint: inputs.fingerprint(),
            scenario: s.name.clone(),
            pattern: s.pattern,
            seed: s.seed,
            bucket_ps: width,
            checkpoint_ps: interval,
            checkpoints: 0,
            duration_ps: s.duration_ps,
            end_ps: 0,
            event_rows: 0,
            event_blocks: 0,
        };
        let mut w = Self {
            conn,
            temp,
            path: path.to_owned(),
            meta,
            bytes: 0,
        };
        w.block("inputs", 0, 1, inputs)?;
        Ok(w)
    }
    fn block(&mut self, kind: &str, start: u64, end: u64, value: &impl Serialize) -> Result<()> {
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::fast());
        {
            let mut buffer = BufWriter::with_capacity(64 * 1024, &mut encoder);
            serde_json::to_writer(&mut buffer, value).map_err(err)?;
            buffer.flush().map_err(err)?;
        }
        if encoder.total_in() > MAX_BLOCK {
            return Err("recording block exceeds 256 MiB".into());
        }
        let bytes = encoder.finish().map_err(err)?;
        self.bytes += bytes.len() as u64;
        if self.bytes > 4 * 1024 * 1024 * 1024 {
            return Err("recording exceeds 4 GiB".into());
        }
        self.conn
            .execute(
                "INSERT INTO blocks VALUES(?,?,?,?,?)",
                params![
                    kind,
                    start.to_be_bytes(),
                    end.to_be_bytes(),
                    digest(&self.meta.fingerprint, kind, start, end, &bytes),
                    bytes
                ],
            )
            .map_err(err)?;
        Ok(())
    }
    fn events(&mut self, o: &mut Observer) -> Result<()> {
        if let (Some(first), Some(last)) = (o.events.first(), o.events.last()) {
            self.block("events", first.tick_ps, last.tick_ps + 1, &o.events)?;
            self.meta.event_blocks += 1;
            self.meta.event_rows += o.events.len() as u64;
            o.events.clear();
        }
        Ok(())
    }
    fn flush(&mut self, m: &Model, o: &mut Observer) -> Result<()> {
        let b = o.rotate(m);
        self.block("bucket", b.start, b.end, &b)?;
        self.events(o)
    }
    pub fn before(&mut self, m: &Model, k: &Kernel, o: &mut Observer) -> Result<()> {
        if k.now - o.bucket.start >= o.width {
            self.flush(m, o)?;
        }
        if o.events.len() >= 8192 {
            self.events(o)?;
        }
        if k.now.is_multiple_of(self.meta.checkpoint_ps) {
            self.block("checkpoint", k.now, k.now + 1, k)?;
            self.meta.checkpoints += 1;
        }
        Ok(())
    }
    pub fn finish(mut self, m: &Model, o: &mut Observer, r: &Report) -> Result<()> {
        self.flush(m, o)?;
        self.meta.end_ps = r.tick_ps + 1;
        let config: u64 = r
            .findings
            .violations
            .values()
            .filter(|v| v.first_ps.is_none())
            .map(|v| v.occurrences)
            .sum();
        *o.decisions.entry(0).or_default() += config;
        self.block("decisions", 0, 1, &o.decisions)?;
        o.failed_roots.sort_unstable();
        self.block("failed_roots", 0, 1, &o.failed_roots)?;
        self.block("report", 0, 1, r)?;
        self.block(
            "metadata",
            0,
            1,
            &serde_json::to_value(&self.meta).map_err(err)?,
        )?;
        self.conn.execute_batch("COMMIT").map_err(err)?;
        self.conn.close().map_err(|(_, e)| err(e))?;
        fs::hard_link(&self.temp.0, &self.path).map_err(err)?;
        Ok(())
    }
}

pub struct Reader {
    conn: Connection,
    pub meta: Metadata,
    pub inputs: Inputs,
    pub model: Model,
    pub rules: Rules,
    scenario: usize,
}
fn decode<T: DeserializeOwned>(identity: &str, kind: &str, row: &rusqlite::Row<'_>) -> Result<T> {
    let start = u64::from_be_bytes(row.get(0).map_err(err)?);
    let end = u64::from_be_bytes(row.get(1).map_err(err)?);
    let checksum: Vec<u8> = row.get(2).map_err(err)?;
    let bytes: Vec<u8> = row.get(3).map_err(err)?;
    if digest(identity, kind, start, end, &bytes) != checksum {
        return Err(format!("damaged {kind} block at {start}ps"));
    }
    let mut raw = vec![];
    ZlibDecoder::new(bytes.as_slice())
        .take(MAX_BLOCK + 1)
        .read_to_end(&mut raw)
        .map_err(err)?;
    if raw.len() as u64 > MAX_BLOCK {
        return Err("oversized recording block".into());
    }
    serde_json::from_slice(&raw).map_err(err)
}
fn get<T: DeserializeOwned>(conn: &Connection, identity: &str, kind: &str, t: u64) -> Result<T> {
    let mut q = conn
        .prepare_cached("SELECT start,end,checksum,payload FROM blocks WHERE kind=? AND start=?")
        .map_err(err)?;
    let mut rows = q.query(params![kind, t.to_be_bytes()]).map_err(err)?;
    decode(
        identity,
        kind,
        rows.next()
            .map_err(err)?
            .ok_or_else(|| format!("missing {kind} at {t}ps"))?,
    )
}
impl Reader {
    pub fn open(path: &str) -> Result<Self> {
        let conn =
            Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(err)?;
        conn.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA query_only=ON; BEGIN;")
            .map_err(err)?;
        let application: i32 = conn
            .query_row("PRAGMA application_id", [], |r| r.get(0))
            .map_err(err)?;
        if application != APPLICATION_ID {
            return Err(
                "incompatible recording format, generate a recording with this engine".into(),
            );
        }
        let meta: Metadata = get(&conn, "", "metadata", 0)?;
        if meta.engine != ENGINE
            || meta.bucket_ps == 0
            || meta.checkpoint_ps == 0
            || meta.end_ps == 0
        {
            return Err("incompatible recording engine or metadata".into());
        }
        let inputs: Inputs = get(&conn, &meta.fingerprint, "inputs", 0)?;
        if inputs.fingerprint() != meta.fingerprint {
            return Err("recording input fingerprint mismatch".into());
        }
        let mut model = input::parse(&inputs.resolved, &inputs.scenarios)?;
        let rules = Rules::parse(&model, &inputs.invariants)?;
        let scenario = model
            .scenarios
            .iter()
            .position(|s| s.name == meta.scenario && s.name == inputs.scenario)
            .ok_or("missing scenario in recording")?;
        if inputs.pattern != meta.pattern || inputs.seed != meta.seed {
            return Err("mismatched traffic pattern".into());
        }
        let s = &mut model.scenarios[scenario];
        s.pattern = inputs.pattern;
        s.seed = inputs.seed;
        s.burst_gap_ps = inputs.burst_gap_ps;
        let mut timing = inputs
            .timing
            .clone()
            .ok_or("missing timing fit in recording")?;
        timing.restore(&model, scenario)?;
        model.scenarios[scenario].timing = Some(timing);
        Ok(Self {
            conn,
            meta,
            inputs,
            model,
            rules,
            scenario,
        })
    }
    pub fn scenario(&self) -> &Scenario {
        &self.model.scenarios[self.scenario]
    }
    pub fn decisions(&self) -> Result<std::collections::BTreeMap<u64, u64>> {
        get(&self.conn, &self.meta.fingerprint, "decisions", 0)
    }
    pub fn failed_roots(&self) -> Result<Vec<u64>> {
        get(&self.conn, &self.meta.fingerprint, "failed_roots", 0)
    }
    pub fn report(&self) -> Result<Report> {
        get(&self.conn, &self.meta.fingerprint, "report", 0)
    }
    pub fn checkpoint(&self, at: u64) -> Result<Kernel> {
        let period = self.meta.checkpoint_ps;
        if at >= self.meta.end_ps {
            return Err(format!(
                "time beyond end of recording ({}ps exclusive)",
                self.meta.end_ps
            ));
        }
        let t = at / period * period;
        let k: Kernel = get(&self.conn, &self.meta.fingerprint, "checkpoint", t)?;
        if k.now != t {
            return Err("checkpoint time mismatch".into());
        }
        Ok(k)
    }
    pub fn buckets(
        &self,
        from: u64,
        to: u64,
        mut visit: impl FnMut(Bucket) -> Result<()>,
    ) -> Result<()> {
        let mut q=self.conn.prepare_cached("SELECT start,end,checksum,payload FROM blocks WHERE kind='bucket' AND start>=? AND start<? ORDER BY start").map_err(err)?;
        let mut rows = q
            .query(params![from.to_be_bytes(), to.to_be_bytes()])
            .map_err(err)?;
        let mut t = from;
        while let Some(row) = rows.next().map_err(err)? {
            let b: Bucket = decode(&self.meta.fingerprint, "bucket", row)?;
            if b.start != t || b.end != t.saturating_add(self.meta.bucket_ps).min(self.meta.end_ps)
            {
                return Err("incomplete bucket sequence".into());
            }
            t = b.end;
            visit(b)?;
        }
        if t != to {
            return Err("missing bucket".into());
        }
        Ok(())
    }
    pub fn events(&self, from: u64, to: u64, mut visit: impl FnMut(Event) -> bool) -> Result<()> {
        // Unlike regular buckets, event blocks can have legitimate gaps.
        // Check the expected cardinality before treating a gap as silence.
        let blocks: u64 = self
            .conn
            .query_row(
                "SELECT count(*) FROM blocks WHERE kind='events'",
                [],
                |row| row.get(0),
            )
            .map_err(err)?;
        if blocks != self.meta.event_blocks {
            return Err("incomplete event index".into());
        }
        let mut q=self.conn.prepare_cached("SELECT start,end,checksum,payload FROM blocks WHERE kind='events' AND start>=COALESCE((SELECT max(start) FROM blocks WHERE kind='events' AND start<=?),x'0000000000000000') AND start<? ORDER BY start").map_err(err)?;
        let mut rows = q
            .query(params![from.to_be_bytes(), to.to_be_bytes()])
            .map_err(err)?;
        while let Some(row) = rows.next().map_err(err)? {
            for event in decode::<Vec<Event>>(&self.meta.fingerprint, "events", row)? {
                if (from..to).contains(&event.tick_ps) && !visit(event) {
                    return Ok(());
                }
            }
        }
        Ok(())
    }
}
