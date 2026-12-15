//! Task-scoped CLI sessions, blocking receipts (`retry_streak`, `unrecovered_failure`, `diff-check`),
//! and separate `explained` vs `acked` accounting for `ibex3c feedback`.

use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::feedback::identity::{git_toplevel, mint_uuid_v4};

pub const MAX_CLI_TELEMETRY_LINES: usize = 500;
pub const DEFAULT_SESSION_GAP_SECS: u64 = 4 * 60 * 60;

pub fn format_utc_rfc3339(epoch_secs: u64) -> String {
    let days = (epoch_secs / 86_400) as i64;
    let rem = epoch_secs % 86_400;
    let hh = rem / 3_600;
    let mm = (rem % 3_600) / 60;
    let ss = rem % 60;
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    format!("{year:04}-{m:02}-{d:02}T{hh:02}:{mm:02}:{ss:02}Z")
}

pub fn now_epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub fn now_rfc3339() -> String {
    format_utc_rfc3339(now_epoch_secs())
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionMeta {
    pub session_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    pub started_at: String,
    pub started_epoch: u64,
    pub last_activity_epoch: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_epoch: Option<u64>,
    #[serde(default)]
    pub sealed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cohort_project_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_git_head: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CliTelemetryLine {
    pub id: String,
    pub ts: String,
    pub epoch: u64,
    pub source: String,
    pub component: String,
    pub verb: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    pub exit: i32,
    pub ms: u64,
    #[serde(default)]
    pub error_codes: Vec<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NoteDetail {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workaround: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

impl NoteDetail {
    pub fn is_empty(&self) -> bool {
        self.expected.is_none()
            && self.observed.is_none()
            && self.workaround.is_none()
            && self.detail.is_none()
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FeedbackNote {
    pub id: String,
    pub ts: String,
    pub component: String,
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub area: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capability: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seam: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receipt_ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_min: Option<u32>,
    pub summary: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<NoteDetail>,
    #[serde(default)]
    pub secret_matches: usize,
    #[serde(default)]
    pub high_entropy_hits: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReceiptAck {
    pub ts: String,
    pub receipt_id: String,
    pub reason: String,
    #[serde(default)]
    pub secret_matches: usize,
    #[serde(default)]
    pub high_entropy_hits: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BlockingReceipt {
    pub id: String,
    pub kind: String,
    pub description: String,
    pub explained: bool,
    pub acked: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuditSummary {
    pub total_receipts: usize,
    pub explained_receipts: usize,
    pub acked_receipts: usize,
    pub unexplained_receipts: usize,
    pub note_count: usize,
    pub workaround_count: usize,
    pub need_count: usize,
    pub win_count: usize,
    pub uncoded_cli_failures: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TelemetryEventExport {
    pub component: String,
    pub source: String,
    pub event_type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verb: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code_or_topic: Option<String>,
    pub count: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub span_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recovered: Option<bool>,
}

pub struct AuditEvaluation {
    pub meta: SessionMeta,
    pub receipts: Vec<BlockingReceipt>,
    pub summary: AuditSummary,
    pub telemetry_events: Vec<TelemetryEventExport>,
    pub cli_commands: usize,
    pub cli_failures: usize,
    pub uncoded_cli_failures: usize,
    pub notes: Vec<FeedbackNote>,
    pub acks: Vec<ReceiptAck>,
}

pub fn feedback_root(project_dir: &Path) -> PathBuf {
    project_dir.join(".ibex3").join("feedback")
}

pub fn session_dir(project_dir: &Path, session_id: &str) -> PathBuf {
    feedback_root(project_dir).join("sessions").join(session_id)
}

fn active_pointer_path(project_dir: &Path) -> PathBuf {
    feedback_root(project_dir).join("active-session")
}

fn is_safe_session_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

fn current_git_head(project_dir: &Path) -> Option<String> {
    let out = Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(project_dir)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let sha = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    if sha.is_empty() { None } else { Some(sha) }
}

pub fn begin_session(project_dir: &Path, cohort_project_id: Option<String>) -> Result<SessionMeta, String> {
    let now = now_epoch_secs();
    let sid = env::var("IBEX3_FEEDBACK_SESSION")
        .ok()
        .filter(|s| is_safe_session_id(s))
        .unwrap_or_else(mint_uuid_v4);
    let meta = SessionMeta {
        session_id: sid.clone(),
        run_id: env::var("EXPO_FEEDBACK_RUN_ID").ok().filter(|s| !s.trim().is_empty()),
        started_at: format_utc_rfc3339(now),
        started_epoch: now,
        last_activity_epoch: now,
        ended_at: None,
        ended_epoch: None,
        sealed: false,
        cohort_project_id,
        base_git_head: current_git_head(project_dir),
    };
    save_session_meta(project_dir, &meta)?;
    if env::var("IBEX3_FEEDBACK_SESSION").is_err() {
        let ptr = active_pointer_path(project_dir);
        if let Some(p) = ptr.parent() {
            fs::create_dir_all(p).map_err(|e| e.to_string())?;
        }
        fs::write(&ptr, &sid).map_err(|e| e.to_string())?;
    }
    Ok(meta)
}

pub fn load_session_meta(project_dir: &Path, sid: &str) -> Option<SessionMeta> {
    fs::read_to_string(session_dir(project_dir, sid).join("meta.json"))
        .ok()
        .and_then(|s| serde_json::from_str::<SessionMeta>(&s).ok())
}

pub fn save_session_meta(project_dir: &Path, meta: &SessionMeta) -> Result<(), String> {
    let dir = session_dir(project_dir, &meta.session_id);
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    fs::write(dir.join("meta.json"), serde_json::to_vec_pretty(meta).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())
}

pub fn resolve_or_create_active_session(
    project_dir: &Path,
    default_label: Option<String>,
) -> Result<SessionMeta, String> {
    let now = now_epoch_secs();
    if let Ok(explicit_sid) = env::var("IBEX3_FEEDBACK_SESSION")
        && is_safe_session_id(&explicit_sid)
    {
        if let Some(mut meta) = load_session_meta(project_dir, &explicit_sid)
            && !meta.sealed
        {
            meta.last_activity_epoch = now;
            let _ = save_session_meta(project_dir, &meta);
            return Ok(meta);
        }
        return begin_session(project_dir, default_label);
    }
    let ptr = active_pointer_path(project_dir);
    if let Ok(sid) = fs::read_to_string(&ptr) {
        let sid = sid.trim();
        if is_safe_session_id(sid)
            && let Some(mut meta) = load_session_meta(project_dir, sid)
            && !meta.sealed
            && now.saturating_sub(meta.last_activity_epoch) <= DEFAULT_SESSION_GAP_SECS
        {
            meta.last_activity_epoch = now;
            let _ = save_session_meta(project_dir, &meta);
            return Ok(meta);
        }
    }
    begin_session(project_dir, default_label)
}

pub fn seal_session(project_dir: &Path, meta: &mut SessionMeta) -> Result<(), String> {
    let now = now_epoch_secs();
    meta.sealed = true;
    meta.ended_epoch = Some(now);
    meta.ended_at = Some(format_utc_rfc3339(now));
    meta.last_activity_epoch = now;
    save_session_meta(project_dir, meta)?;
    let ptr = active_pointer_path(project_dir);
    if let Ok(cur) = fs::read_to_string(&ptr)
        && cur.trim() == meta.session_id
    {
        let _ = fs::remove_file(&ptr);
    }
    Ok(())
}

pub fn read_jsonl<T: for<'de> Deserialize<'de>>(path: &Path) -> Vec<T> {
    let Ok(text) = fs::read_to_string(path) else {
        return Vec::new();
    };
    text.lines()
        .filter(|l| !l.trim().is_empty())
        .filter_map(|l| serde_json::from_str::<T>(l).ok())
        .collect()
}

fn append_single_jsonl<T: Serialize>(path: &Path, item: &T) -> Result<(), String> {
    let line = serde_json::to_string(item).map_err(|e| e.to_string())?;
    let mut f = OpenOptions::new().create(true).append(true).open(path).map_err(|e| e.to_string())?;
    writeln!(f, "{line}").map_err(|e| e.to_string())
}

pub fn append_cli_telemetry(project_dir: &Path, sid: &str, mut line: CliTelemetryLine) -> Result<(), String> {
    let dir = session_dir(project_dir, sid);
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let path = dir.join("telemetry.jsonl");
    let mut all = read_jsonl::<CliTelemetryLine>(&path);
    line.id = format!("r-{:03}", all.len() + 1);
    all.push(line);
    while all.len() > MAX_CLI_TELEMETRY_LINES {
        if let Some(pos) = all.iter().position(|e| e.exit == 0) {
            all.remove(pos);
        } else {
            all.remove(0);
        }
    }
    let mut out = String::new();
    for item in &all {
        out.push_str(&serde_json::to_string(item).map_err(|e| e.to_string())?);
        out.push('\n');
    }
    fs::write(&path, out).map_err(|e| e.to_string())
}

pub fn append_note(project_dir: &Path, sid: &str, mut note: FeedbackNote) -> Result<FeedbackNote, String> {
    let dir = session_dir(project_dir, sid);
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let path = dir.join("notes.jsonl");
    let existing = read_jsonl::<FeedbackNote>(&path);
    note.id = format!("n-{:03}", existing.len() + 1);
    append_single_jsonl(&path, &note)?;
    Ok(note)
}

pub fn append_ack(project_dir: &Path, sid: &str, ack: &ReceiptAck) -> Result<(), String> {
    let dir = session_dir(project_dir, sid);
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    append_single_jsonl(&dir.join("acks.jsonl"), ack)
}

fn local_git_changed_file_count(project_dir: &Path, base_head: Option<&str>) -> usize {
    if git_toplevel(project_dir).is_none() {
        return 0;
    }
    let mut files: BTreeSet<String> = BTreeSet::new();
    if let Ok(out) = Command::new("git").args(["status", "--porcelain"]).current_dir(project_dir).output()
        && out.status.success()
    {
        for line in String::from_utf8_lossy(&out.stdout).lines() {
            let trimmed = line.trim();
            if trimmed.len() >= 4 {
                let p = trimmed[3..].trim();
                if !p.starts_with(".ibex3/") {
                    files.insert(p.to_owned());
                }
            }
        }
    }
    if let Some(base) = base_head
        && let Ok(out) = Command::new("git").args(["diff", "--name-only", base, "HEAD"]).current_dir(project_dir).output()
        && out.status.success()
    {
        for line in String::from_utf8_lossy(&out.stdout).lines() {
            let p = line.trim();
            if !p.is_empty() && !p.starts_with(".ibex3/") {
                files.insert(p.to_owned());
            }
        }
    }
    files.len()
}

/// Failure count, first epoch, last epoch, error codes, first event id.
type FailureStreak = (usize, u64, u64, BTreeSet<String>, String);

pub fn evaluate_session_audit(project_dir: &Path, meta: &SessionMeta) -> AuditEvaluation {
    let dir = session_dir(project_dir, &meta.session_id);
    let cli_lines = read_jsonl::<CliTelemetryLine>(&dir.join("telemetry.jsonl"));
    let notes = read_jsonl::<FeedbackNote>(&dir.join("notes.jsonl"));
    let acks = read_jsonl::<ReceiptAck>(&dir.join("acks.jsonl"));

    let explained_refs: BTreeSet<String> = notes.iter().filter_map(|n| n.receipt_ref.clone()).collect();
    let acked_refs: BTreeSet<String> = acks.iter().map(|a| a.receipt_id.clone()).collect();

    let mut receipts = Vec::new();
    let mut telemetry_events = Vec::new();
    let mut cli_failures = 0usize;
    let mut uncoded_cli_failures = 0usize;
    let mut open_streak: BTreeMap<(String, Option<String>), FailureStreak> = BTreeMap::new();

    for line in &cli_lines {
        let key = (line.verb.clone(), line.target.clone());
        if line.exit != 0 {
            cli_failures += 1;
            if line.error_codes.iter().any(|c| c == "UNCODED") || line.error_codes.is_empty() {
                uncoded_cli_failures += 1;
            }
            let entry = open_streak.entry(key).or_insert_with(|| {
                (0usize, line.epoch, line.epoch, BTreeSet::new(), line.id.clone())
            });
            entry.0 += 1;
            entry.2 = line.epoch;
            for c in &line.error_codes {
                entry.3.insert(c.clone());
            }
        } else if let Some((count, first_ep, _, codes, first_id)) = open_streak.remove(&key)
            && count >= 2
        {
            let span_ms = line.epoch.saturating_sub(first_ep).saturating_mul(1000);
            let codes_str = codes.iter().cloned().collect::<Vec<_>>().join(", ");
            let explained = explained_refs.contains(&first_id);
            let acked = !explained && acked_refs.contains(&first_id);
            receipts.push(BlockingReceipt {
                id: first_id,
                kind: "retry_streak".to_owned(),
                description: format!("ibex3c `{}` failed {count}x ({codes_str}) before passing ({}s)", key.0, span_ms / 1000),
                explained,
                acked,
            });
            telemetry_events.push(TelemetryEventExport {
                component: "ibex3".to_owned(),
                source: "cli".to_owned(),
                event_type: "retry_streak".to_owned(),
                verb: Some(key.0),
                target: key.1,
                code_or_topic: codes.into_iter().next(),
                count: count as u64,
                span_ms: Some(span_ms),
                recovered: Some(true),
            });
        }
    }

    for ((verb, target), (count, first_ep, last_ep, codes, first_id)) in open_streak {
        let span_ms = last_ep.saturating_sub(first_ep).saturating_mul(1000);
        let codes_str = codes.iter().cloned().collect::<Vec<_>>().join(", ");
        let explained = explained_refs.contains(&first_id);
        let acked = !explained && acked_refs.contains(&first_id);
        receipts.push(BlockingReceipt {
            id: first_id,
            kind: "unrecovered_failure".to_owned(),
            description: format!("ibex3c `{verb}` exited non-zero {count}x ({codes_str}) — not yet passed"),
            explained,
            acked,
        });
        telemetry_events.push(TelemetryEventExport {
            component: "ibex3".to_owned(),
            source: "cli".to_owned(),
            event_type: if count >= 2 { "retry_streak" } else { "error_code" }.to_owned(),
            verb: Some(verb),
            target,
            code_or_topic: codes.into_iter().next(),
            count: count as u64,
            span_ms: if count >= 2 { Some(span_ms) } else { None },
            recovered: Some(false),
        });
    }

    let workaround_count = notes.iter().filter(|n| n.kind == "workaround").count();
    let need_count = notes.iter().filter(|n| n.kind == "need").count();
    let win_count = notes.iter().filter(|n| n.kind == "win").count();
    let changed_files = local_git_changed_file_count(project_dir, meta.base_git_head.as_deref());
    if changed_files > 0 {
        let rid = "diff-check".to_owned();
        let explained = (workaround_count + need_count + win_count > 0) || explained_refs.contains(&rid);
        let acked = !explained && acked_refs.contains(&rid);
        receipts.push(BlockingReceipt {
            id: rid,
            kind: "diff_check".to_owned(),
            description: format!(
                "local diff ({changed_files} file(s) changed, local only — never uploaded): did you hand-roll any helper, shim, or .ibx.ts workaround even though tests pass?"
            ),
            explained,
            acked,
        });
    }

    let total_receipts = receipts.len();
    let explained_receipts = receipts.iter().filter(|r| r.explained).count();
    let acked_receipts = receipts.iter().filter(|r| !r.explained && r.acked).count();
    let unexplained_receipts = total_receipts.saturating_sub(explained_receipts + acked_receipts);

    AuditEvaluation {
        meta: meta.clone(),
        receipts,
        summary: AuditSummary {
            total_receipts,
            explained_receipts,
            acked_receipts,
            unexplained_receipts,
            note_count: notes.len(),
            workaround_count,
            need_count,
            win_count,
            uncoded_cli_failures,
        },
        telemetry_events,
        cli_commands: cli_lines.len(),
        cli_failures,
        uncoded_cli_failures,
        notes,
        acks,
    }
}
