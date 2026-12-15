//! `ibex3c feedback` — Authoring Diaries v2 standalone compiler CLI (`LLP 5000.033 §7.2`).
//! Lives strictly in `ibex-compiler-cli` (`ibex3c`); links zero bytes into `ibex-vm`/`ibex-cli`.

pub mod identity;
pub mod redact;
pub mod session;
pub mod surface;

use std::collections::BTreeMap;
use std::env;
use std::ffi::OsString;
use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use serde::{Deserialize, Serialize};

use identity::{
    ConsentMode, canonical_project_key, compute_workspace_id, effective_consent,
    is_agent_sandbox_env, is_ephemeral_env, is_globally_disabled, load_config, reset_machine_salt,
    save_config, sha256_hex,
};
use redact::{redact_text, sanitize_repro_url};
use session::{
    AuditEvaluation, CliTelemetryLine, FeedbackNote, NoteDetail, ReceiptAck, append_ack,
    append_cli_telemetry, append_note, begin_session, evaluate_session_audit, feedback_root,
    format_utc_rfc3339, now_epoch_secs, now_rfc3339, resolve_or_create_active_session,
    seal_session,
};
use surface::{Ibex3SurfaceSummary, compute_ibex_surface_summary};

const DEFAULT_ENDPOINT: &str = "https://diaries.snapback.dev";

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StagedEnvelope {
    payload: serde_json::Value,
    secret_matches: usize,
    high_entropy_hits: usize,
    payload_sha256: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SentReceipt {
    id: String,
    delete_token: String,
    session_id: String,
    sent_at: String,
    endpoint: String,
}

pub fn is_feedback_invocation(args: &[OsString]) -> bool {
    args.first().and_then(|s| s.to_str()) == Some("feedback")
}

/// Phase 0 thin exit hook for `ibex3c` compiles (skips `feedback` and `--help`/`--version`).
pub fn record_cli_exit(raw_args: &[OsString], exit_code: i32, duration_ms: u64, err_code: Option<&str>) {
    if is_feedback_invocation(raw_args) {
        return;
    }
    if raw_args.is_empty()
        || raw_args
            .iter()
            .any(|a| matches!(a.to_str(), Some("-h" | "--help" | "-V" | "--version")))
    {
        return;
    }
    let project_dir = env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let consent = effective_consent(&project_dir);
    if consent.mode == ConsentMode::Never || is_globally_disabled() {
        return;
    }
    let looks_like_project = project_dir.join(".ibex3").is_dir()
        || project_dir.join(".ibex").is_dir()
        || env::var("IBEX3_FEEDBACK_SESSION").is_ok();
    if !looks_like_project {
        return;
    }
    let Ok(meta) = resolve_or_create_active_session(&project_dir, consent.cohort_project_id) else {
        return;
    };
    let is_ibx = raw_args.iter().any(|a| {
        a.to_str().is_some_and(|s| s == "--ibx" || s.ends_with(".ibx.ts"))
    });
    let is_aot = raw_args.iter().any(|a| a.to_str().is_some_and(|s| s.starts_with("--aot")));
    let verb = if is_ibx { "ibx" } else if is_aot { "aot" } else { "compile" };
    let target = if is_ibx { Some("ibx".to_owned()) } else if is_aot { Some("native".to_owned()) } else { Some("ibc".to_owned()) };
    let error_codes = if exit_code != 0 {
        vec![err_code.unwrap_or("UNCODED").to_owned()]
    } else {
        Vec::new()
    };
    let _ = append_cli_telemetry(
        &project_dir,
        &meta.session_id,
        CliTelemetryLine {
            id: String::new(),
            ts: now_rfc3339(),
            epoch: now_epoch_secs(),
            source: "cli".to_owned(),
            component: "ibex3".to_owned(),
            verb: verb.to_owned(),
            target,
            exit: exit_code,
            ms: duration_ms,
            error_codes,
        },
    );
}

pub fn run_feedback_cli(raw_args: &[OsString]) -> ExitCode {
    let args: Vec<String> = raw_args
        .iter()
        .skip(1)
        .map(|s| s.to_string_lossy().into_owned())
        .collect();
    match dispatch(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(msg) => {
            if let Some(rest) = msg.strip_prefix("__EXIT_2__:") {
                if !rest.is_empty() {
                    eprintln!("ibex3c feedback: {rest}");
                }
                return ExitCode::from(2);
            }
            eprintln!("ibex3c feedback: {msg}");
            ExitCode::FAILURE
        }
    }
}

fn dispatch(args: &[String]) -> Result<(), String> {
    let Some((sub, rest)) = args.split_first() else {
        print_help();
        return Ok(());
    };
    let project_dir = env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    match sub.as_str() {
        "-h" | "--help" | "help" => {
            print_help();
            Ok(())
        }
        "status" => cmd_status(&project_dir),
        "begin" => cmd_begin(&project_dir, rest),
        "note" => cmd_note(&project_dir, rest),
        "need" => cmd_need(&project_dir, rest),
        "checkpoint" => cmd_checkpoint(&project_dir, rest),
        "ack" => cmd_ack(&project_dir, rest),
        "audit" => cmd_audit(&project_dir, rest),
        "preview" => cmd_preview(&project_dir, rest),
        "stage" => cmd_stage(&project_dir, rest),
        "send" => cmd_send(&project_dir, rest),
        "delete" => cmd_delete(&project_dir, rest),
        "ask" => set_mode(&project_dir, ConsentMode::Ask, false),
        "local" => set_mode(&project_dir, ConsentMode::Local, false),
        "never" => set_mode(&project_dir, ConsentMode::Never, false),
        "always" => set_mode(&project_dir, ConsentMode::Always, rest.iter().any(|a| a == "--include-surface")),
        "allow-source-disclosure" => set_source_disclosure(true),
        "disallow-source-disclosure" => set_source_disclosure(false),
        "cohort" => {
            let label = rest.first().ok_or("usage: ibex3c feedback cohort <label>")?;
            let mut cfg = load_config();
            cfg.projects.entry(canonical_project_key(&project_dir)).or_default().cohort_project_id =
                Some(label.trim().to_owned());
            save_config(&cfg)?;
            println!("Saved local cohortProjectId `{}`.", label.trim());
            Ok(())
        }
        "reset-id" => {
            let pref = reset_machine_salt()?;
            println!("Rotated machine feedback salt (prefix: {pref}...).");
            Ok(())
        }
        "clear" => {
            let root = feedback_root(&project_dir);
            if root.exists() {
                fs::remove_dir_all(&root).map_err(|e| e.to_string())?;
            }
            println!("Cleared local feedback state under {}", root.display());
            Ok(())
        }
        other => Err(format!("unknown subcommand `{other}` (run `ibex3c feedback --help`)")),
    }
}

fn print_help() {
    println!(
        "ibex3c feedback — Authoring Diaries v2 for ibex3 (LLP 5000.033)\n\
         Subcommands: begin | note | need | checkpoint | ack | audit | preview | stage | send | delete | status | ask | local | always [--include-surface] | never | cohort <label> | reset-id | clear"
    );
}

type Flags = BTreeMap<String, Vec<String>>;

fn parse_args(args: &[String], bool_flags: &[&str]) -> Result<(Flags, Vec<String>), String> {
    let mut flags = Flags::new();
    let mut pos = Vec::new();
    let mut i = 0;
    let mut after_sep = false;
    while i < args.len() {
        let a = &args[i];
        if !after_sep && a == "--" {
            after_sep = true;
            i += 1;
            continue;
        }
        if !after_sep && a.starts_with("--") {
            if bool_flags.contains(&a.as_str()) {
                flags.entry(a.clone()).or_default().push("true".to_owned());
                i += 1;
            } else {
                let v = args.get(i + 1).ok_or_else(|| format!("flag `{a}` requires a value"))?;
                flags.entry(a.clone()).or_default().push(v.clone());
                i += 2;
            }
        } else {
            pos.push(a.clone());
            i += 1;
        }
    }
    Ok((flags, pos))
}

fn first_flag(flags: &Flags, k: &str) -> Option<String> {
    flags.get(k).and_then(|v| v.first()).cloned()
}

fn set_mode(project_dir: &Path, mode: ConsentMode, include_surface: bool) -> Result<(), String> {
    let mut cfg = load_config();
    let entry = cfg.projects.entry(canonical_project_key(project_dir)).or_default();
    entry.mode = mode.clone();
    entry.include_surface = include_surface && mode == ConsentMode::Always;
    save_config(&cfg)?;
    println!("Updated ibex3 feedback mode to `{mode:?}` (include_surface={include_surface}).");
    Ok(())
}

fn set_source_disclosure(allow: bool) -> Result<(), String> {
    let mut cfg = load_config();
    cfg.allow_source_disclosure = allow;
    save_config(&cfg)?;
    println!("Updated per-user Source Disclosure opt-in to `{allow}`.");
    Ok(())
}

fn cmd_status(project_dir: &Path) -> Result<(), String> {
    let consent = effective_consent(project_dir);
    let cfg = load_config();
    println!(
        "{}",
        serde_json::to_string_pretty(&serde_json::json!({
            "product": "ibex3",
            "mode": consent.mode,
            "includeSurface": consent.include_surface,
            "allowSourceDisclosure": cfg.allow_source_disclosure,
            "cohortProjectId": consent.cohort_project_id,
            "workspaceId": compute_workspace_id(project_dir),
            "ephemeral": is_ephemeral_env(),
            "agentSandbox": is_agent_sandbox_env(),
            "hasIngestToken": ingest_token().is_some(),
            "endpoint": collector_endpoint(None),
        }))
        .unwrap()
    );
    Ok(())
}

fn cmd_begin(project_dir: &Path, args: &[String]) -> Result<(), String> {
    let consent = effective_consent(project_dir);
    if consent.mode == ConsentMode::Never {
        return Ok(());
    }
    let (flags, _) = parse_args(args, &[])?;
    let meta = begin_session(project_dir, first_flag(&flags, "--label").or(consent.cohort_project_id))?;
    println!("Started feedback session {}", meta.session_id);
    Ok(())
}

fn cmd_note(project_dir: &Path, args: &[String]) -> Result<(), String> {
    let consent = effective_consent(project_dir);
    if consent.mode == ConsentMode::Never {
        return Ok(());
    }
    let (flags, pos) = parse_args(args, &["--detail-stdin"])?;
    let kind = first_flag(&flags, "--kind").ok_or("note requires --kind workaround|rough|win")?;
    if !matches!(kind.as_str(), "workaround" | "rough" | "win") {
        return Err(format!("invalid --kind `{kind}`"));
    }
    let summary_raw = pos.join(" ").trim().to_owned();
    if summary_raw.is_empty() {
        return Err("note requires a factual summary line".into());
    }
    let meta = resolve_or_create_active_session(project_dir, consent.cohort_project_id)?;
    let sr = redact_text(&summary_raw);
    let mut secret_matches = sr.secret_matches;
    let mut high_entropy_hits = sr.high_entropy_hits;
    let mut detail = NoteDetail::default();
    for (flag, slot) in [
        ("--expected", &mut detail.expected),
        ("--observed", &mut detail.observed),
        ("--workaround", &mut detail.workaround),
    ] {
        if let Some(v) = first_flag(&flags, flag) {
            let r = redact_text(&v);
            secret_matches += r.secret_matches;
            high_entropy_hits += r.high_entropy_hits;
            *slot = Some(r.redacted);
        }
    }
    if flags.contains_key("--detail-stdin") {
        let mut buf = String::new();
        std::io::stdin().read_to_string(&mut buf).map_err(|e| e.to_string())?;
        if !buf.trim().is_empty() {
            let r = redact_text(buf.trim());
            secret_matches += r.secret_matches;
            high_entropy_hits += r.high_entropy_hits;
            detail.detail = Some(r.redacted);
        }
    }
    let note = FeedbackNote {
        id: String::new(),
        ts: now_rfc3339(),
        component: "ibex3".to_owned(),
        kind,
        area: first_flag(&flags, "--area"),
        capability: None,
        status: None,
        error_code: first_flag(&flags, "--code"),
        seam: first_flag(&flags, "--seam"),
        receipt_ref: first_flag(&flags, "--for"),
        cost_min: first_flag(&flags, "--cost-min").and_then(|s| s.parse().ok()),
        summary: sr.redacted,
        detail: if detail.is_empty() { None } else { Some(detail) },
        secret_matches,
        high_entropy_hits,
    };
    let saved = append_note(project_dir, &meta.session_id, note)?;
    println!("Recorded {} [{}] in session {}", saved.kind, saved.id, meta.session_id);
    Ok(())
}

fn cmd_need(project_dir: &Path, args: &[String]) -> Result<(), String> {
    let consent = effective_consent(project_dir);
    if consent.mode == ConsentMode::Never {
        return Ok(());
    }
    let (flags, pos) = parse_args(args, &[])?;
    let cap = pos.first().cloned().ok_or("usage: ibex3c feedback need <capability> --status provided|by-hand|missing")?;
    let status = first_flag(&flags, "--status").ok_or("need requires --status provided|by-hand|missing")?;
    if !matches!(status.as_str(), "provided" | "by-hand" | "missing") {
        return Err(format!("invalid --status `{status}`"));
    }
    let meta = resolve_or_create_active_session(project_dir, consent.cohort_project_id)?;
    let raw = if pos.len() > 1 { pos[1..].join(" ") } else { format!("capability `{cap}` ({status})") };
    let r = redact_text(&raw);
    let saved = append_note(
        project_dir,
        &meta.session_id,
        FeedbackNote {
            id: String::new(),
            ts: now_rfc3339(),
            component: "ibex3".to_owned(),
            kind: "need".to_owned(),
            area: first_flag(&flags, "--area"),
            capability: Some(cap),
            status: Some(status),
            error_code: None,
            seam: first_flag(&flags, "--seam"),
            receipt_ref: first_flag(&flags, "--for"),
            cost_min: first_flag(&flags, "--cost-min").and_then(|s| s.parse().ok()),
            summary: r.redacted,
            detail: None,
            secret_matches: r.secret_matches,
            high_entropy_hits: r.high_entropy_hits,
        },
    )?;
    println!("Recorded need [{}] in session {}", saved.id, meta.session_id);
    Ok(())
}

fn cmd_checkpoint(project_dir: &Path, args: &[String]) -> Result<(), String> {
    let consent = effective_consent(project_dir);
    if consent.mode == ConsentMode::Never {
        return Ok(());
    }
    let (flags, pos) = parse_args(args, &[])?;
    let stage = pos.first().cloned().ok_or("usage: ibex3c feedback checkpoint <stage> --status smooth|rough")?;
    let status = first_flag(&flags, "--status").ok_or("checkpoint requires --status smooth|rough")?;
    let meta = resolve_or_create_active_session(project_dir, consent.cohort_project_id)?;
    let raw = if pos.len() > 1 { pos[1..].join(" ") } else { format!("checkpoint `{stage}` ({status})") };
    let r = redact_text(&raw);
    let saved = append_note(
        project_dir,
        &meta.session_id,
        FeedbackNote {
            id: String::new(),
            ts: now_rfc3339(),
            component: "ibex3".to_owned(),
            kind: "checkpoint".to_owned(),
            area: Some(stage),
            capability: None,
            status: Some(status),
            error_code: None,
            seam: None,
            receipt_ref: None,
            cost_min: None,
            summary: r.redacted,
            detail: None,
            secret_matches: r.secret_matches,
            high_entropy_hits: r.high_entropy_hits,
        },
    )?;
    println!("Recorded checkpoint [{}] in session {}", saved.id, meta.session_id);
    Ok(())
}

fn cmd_ack(project_dir: &Path, args: &[String]) -> Result<(), String> {
    let consent = effective_consent(project_dir);
    if consent.mode == ConsentMode::Never {
        return Ok(());
    }
    if args.len() < 2 {
        return Err("usage: ibex3c feedback ack <receipt-id> \"<reason>\"".into());
    }
    let meta = resolve_or_create_active_session(project_dir, consent.cohort_project_id)?;
    let r = redact_text(&args[1..].join(" "));
    append_ack(
        project_dir,
        &meta.session_id,
        &ReceiptAck {
            ts: now_rfc3339(),
            receipt_id: args[0].clone(),
            reason: r.redacted,
            secret_matches: r.secret_matches,
            high_entropy_hits: r.high_entropy_hits,
        },
    )?;
    println!("Acknowledged receipt `{}`.", args[0]);
    Ok(())
}

fn cmd_audit(project_dir: &Path, args: &[String]) -> Result<(), String> {
    let consent = effective_consent(project_dir);
    if consent.mode == ConsentMode::Never {
        return Ok(());
    }
    let as_json = args.iter().any(|a| a == "--json");
    let meta = resolve_or_create_active_session(project_dir, consent.cohort_project_id)?;
    let eval = evaluate_session_audit(project_dir, &meta);
    if as_json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "sessionId": eval.meta.session_id,
                "summary": eval.summary,
                "receipts": eval.receipts,
            }))
            .unwrap()
        );
    } else {
        println!("Session feedback audit (session {}, ibex3 {}):", eval.meta.session_id, env!("CARGO_PKG_VERSION"));
        for (idx, r) in eval.receipts.iter().filter(|r| !r.explained && !r.acked).enumerate() {
            println!("  {}. [{}] {}", idx + 1, r.id, r.description);
        }
        println!(
            "Notes: {} workaround, {} need, {} win. Receipts: {} explained, {} acked, {} unexplained.",
            eval.summary.workaround_count, eval.summary.need_count, eval.summary.win_count,
            eval.summary.explained_receipts, eval.summary.acked_receipts, eval.summary.unexplained_receipts,
        );
    }
    if eval.summary.unexplained_receipts > 0 {
        return Err(format!("__EXIT_2__:{} blocking receipt(s) still unexplained", eval.summary.unexplained_receipts));
    }
    Ok(())
}

fn detect_coexisting(project_dir: &Path) -> Vec<serde_json::Value> {
    let mut out = Vec::new();
    if project_dir.join("app.contract").exists() || project_dir.join("exact.json").exists() {
        out.push(serde_json::json!({ "product": "exact3" }));
    }
    if project_dir.join("schema.ts").exists() || project_dir.join("manifest.json").exists() {
        out.push(serde_json::json!({ "product": "snapback6" }));
    }
    out
}

fn build_staged(
    project_dir: &Path,
    eval: &AuditEvaluation,
    include_surface: bool,
    repro_url_raw: Option<&str>,
    explicit_agent: Option<&str>,
) -> Result<StagedEnvelope, String> {
    let repro_url = match repro_url_raw {
        Some(raw) => Some(sanitize_repro_url(raw).ok_or("invalid --repro-url (must be https://)")?),
        None => None,
    };
    let surface: Option<Ibex3SurfaceSummary> = if include_surface {
        Some(compute_ibex_surface_summary(project_dir))
    } else {
        None
    };
    let mut secret_matches = 0usize;
    let mut high_entropy_hits = 0usize;
    for n in &eval.notes {
        secret_matches += n.secret_matches;
        high_entropy_hits += n.high_entropy_hits;
        let r = redact_text(&n.summary);
        secret_matches += r.secret_matches;
        high_entropy_hits += r.high_entropy_hits;
    }
    for a in &eval.acks {
        secret_matches += a.secret_matches;
        high_entropy_hits += a.high_entropy_hits;
    }
    let agent = explicit_agent
        .map(|s| s.to_ascii_lowercase())
        .or_else(|| env::var("CODEX_THREAD_ID").ok().map(|_| "codex".to_owned()))
        .or_else(|| env::var("CLAUDECODE").ok().map(|_| "claude".to_owned()))
        .unwrap_or_else(|| if std::io::stdin().is_terminal() { "human".to_owned() } else { "unknown".to_owned() });

    let consent = effective_consent(project_dir);
    let mut payload = serde_json::json!({
        "schemaVersion": 2,
        "product": "ibex3",
        "version": env!("CARGO_PKG_VERSION"),
        "runId": eval.meta.run_id,
        "sessionId": eval.meta.session_id,
        "startedAt": eval.meta.started_at,
        "endedAt": eval.meta.ended_at.clone().unwrap_or_else(|| format_utc_rfc3339(now_epoch_secs())),
        "cohortProjectId": eval.meta.cohort_project_id.clone().or(consent.cohort_project_id),
        "workspaceId": compute_workspace_id(project_dir),
        "ephemeral": is_ephemeral_env(),
        "agent": agent,
        "platform": format!("{} {}", env::consts::OS, env::consts::ARCH),
        "tier": if surface.is_some() { 2 } else { 1 },
        "components": [{
            "product": "ibex3",
            "version": env!("CARGO_PKG_VERSION"),
            "mode": "cli",
            "features": []
        }],
        "coexisting": detect_coexisting(project_dir),
        "auditSummary": eval.summary,
        "items": eval.notes,
        "acks": eval.acks,
        "telemetry": {
            "cliCommands": eval.cli_commands,
            "cliFailures": eval.cli_failures,
            "uncodedCliFailures": eval.uncoded_cli_failures,
            "events": eval.telemetry_events,
        },
    });
    if let Some(u) = repro_url {
        payload["reproUrl"] = serde_json::Value::String(u);
    }
    if let Some(s) = surface {
        payload["surfaceSummary"] = serde_json::to_value(s).map_err(|e| e.to_string())?;
    }
    let bytes = serde_json::to_vec(&payload).map_err(|e| e.to_string())?;
    Ok(StagedEnvelope {
        payload,
        secret_matches,
        high_entropy_hits,
        payload_sha256: sha256_hex(&bytes),
    })
}

fn cmd_preview(project_dir: &Path, args: &[String]) -> Result<(), String> {
    let (flags, _) = parse_args(args, &["--surface"])?;
    let consent = effective_consent(project_dir);
    let meta = resolve_or_create_active_session(project_dir, consent.cohort_project_id)?;
    let eval = evaluate_session_audit(project_dir, &meta);
    let staged = build_staged(
        project_dir,
        &eval,
        flags.contains_key("--surface"),
        first_flag(&flags, "--repro-url").as_deref(),
        first_flag(&flags, "--agent").as_deref(),
    )?;
    println!("{}", serde_json::to_string_pretty(&staged.payload).unwrap());
    Ok(())
}

fn write_staged(project_dir: &Path, staged: &StagedEnvelope) -> Result<PathBuf, String> {
    let dir = feedback_root(project_dir).join("staged");
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let sid = staged.payload["sessionId"].as_str().unwrap_or("session");
    let path = dir.join(format!("{sid}.json"));
    fs::write(&path, serde_json::to_vec_pretty(staged).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    Ok(path)
}

fn cmd_stage(project_dir: &Path, args: &[String]) -> Result<(), String> {
    let consent = effective_consent(project_dir);
    if consent.mode == ConsentMode::Never {
        return Ok(());
    }
    let (flags, _) = parse_args(args, &["--surface"])?;
    let meta = resolve_or_create_active_session(project_dir, consent.cohort_project_id)?;
    let eval = evaluate_session_audit(project_dir, &meta);
    let staged = build_staged(
        project_dir,
        &eval,
        flags.contains_key("--surface"),
        first_flag(&flags, "--repro-url").as_deref(),
        first_flag(&flags, "--agent").as_deref(),
    )?;
    let path = write_staged(project_dir, &staged)?;
    let mut m = eval.meta.clone();
    seal_session(project_dir, &mut m)?;
    println!("Staged session {} at {}", m.session_id, path.display());
    Ok(())
}

fn collector_endpoint(explicit: Option<&str>) -> String {
    explicit
        .map(str::to_owned)
        .or_else(|| env::var("IBEX3_FEEDBACK_ENDPOINT").ok())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_ENDPOINT.to_owned())
}

fn ingest_token() -> Option<String> {
    env::var("IBEX3_FEEDBACK_TOKEN").ok().filter(|s| !s.trim().is_empty())
}

fn curl_request(method: &str, url: &str, headers: &[(&str, &str)], body: Option<&[u8]>) -> Result<(u16, String), String> {
    let mut cmd = Command::new("curl");
    cmd.args(["-sS", "--max-time", "15", "-X", method, "-w", "\n%{http_code}"]);
    for (k, v) in headers {
        cmd.args(["-H", &format!("{k}: {v}")]);
    }
    let tmp_body = if let Some(b) = body {
        let p = env::temp_dir().join(format!("ibex3-fb-{}.json", identity::mint_uuid_v4()));
        fs::write(&p, b).map_err(|e| e.to_string())?;
        cmd.args(["--data-binary", &format!("@{}", p.display())]);
        Some(p)
    } else {
        None
    };
    cmd.arg(url);
    let out = cmd.output().map_err(|e| format!("curl failed: {e}"));
    if let Some(p) = tmp_body {
        let _ = fs::remove_file(p);
    }
    let out = out?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_owned());
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let (resp_body, code_str) = text.rsplit_once('\n').unwrap_or(("", text.trim()));
    let status = code_str.trim().parse::<u16>().unwrap_or(0);
    Ok((status, resp_body.to_owned()))
}

fn prompt_dev_tty(prompt: &str) -> Result<bool, String> {
    #[cfg(unix)]
    {
        let mut tty = OpenOptions::new().read(true).write(true).open("/dev/tty")
            .map_err(|_| "no interactive /dev/tty available".to_owned())?;
        write!(tty, "{prompt}").map_err(|e| e.to_string())?;
        tty.flush().map_err(|e| e.to_string())?;
        let mut line = String::new();
        BufReader::new(tty).read_line(&mut line).map_err(|e| e.to_string())?;
        Ok(matches!(line.trim().to_ascii_lowercase().as_str(), "y" | "yes"))
    }
    #[cfg(not(unix))]
    {
        let _ = prompt;
        Err("interactive confirmation requires Unix /dev/tty".into())
    }
}

fn cmd_send(project_dir: &Path, args: &[String]) -> Result<(), String> {
    let (flags, _) = parse_args(args, &["--surface", "--yes"])?;
    let consent = effective_consent(project_dir);
    if consent.mode == ConsentMode::Never {
        return Err("feedback is disabled (`never`)".into());
    }
    if consent.mode == ConsentMode::Local {
        return Err("project consent is `local`".into());
    }
    let (staged, maybe_meta) = if let Some(sid) = first_flag(&flags, "--staged") {
        let p = feedback_root(project_dir).join("staged").join(format!("{sid}.json"));
        let raw = fs::read_to_string(&p).map_err(|e| format!("read staged `{sid}`: {e}"))?;
        (serde_json::from_str::<StagedEnvelope>(&raw).map_err(|e| e.to_string())?, None)
    } else {
        let meta = resolve_or_create_active_session(project_dir, consent.cohort_project_id.clone())?;
        let eval = evaluate_session_audit(project_dir, &meta);
        let envl = build_staged(
            project_dir,
            &eval,
            flags.contains_key("--surface"),
            first_flag(&flags, "--repro-url").as_deref(),
            first_flag(&flags, "--agent").as_deref(),
        )?;
        (envl, Some(eval.meta))
    };

    let token = ingest_token();
    let auto_send = env::var("IBEX3_FEEDBACK_AUTO_SEND")
        .ok()
        .map(|v| v.trim() == "1" || v.trim().eq_ignore_ascii_case("true"))
        .unwrap_or(false);
    let is_tty = std::io::stdin().is_terminal() && std::io::stdout().is_terminal();
    let in_sandbox = is_agent_sandbox_env();
    let has_scan_hit = staged.secret_matches > 0 || staged.high_entropy_hits > 0;
    let wants_tier2 = staged.payload["tier"].as_u64().unwrap_or(1) >= 2;

    let mut should_prompt = false;
    let stage_reason: Option<&str> = if auto_send {
        if token.is_none() {
            Some("IBEX3_FEEDBACK_AUTO_SEND=1 requires IBEX3_FEEDBACK_TOKEN — staged locally")
        } else if has_scan_hit {
            Some("unattended send failed closed on secret/high-entropy hit — staged locally")
        } else {
            None
        }
    } else if in_sandbox {
        Some("agent/sandbox marker detected without token-bound AUTO_SEND — staged locally")
    } else {
        match consent.mode {
            ConsentMode::Ask => {
                if is_tty {
                    should_prompt = true;
                    None
                } else {
                    Some("project consent is `ask` on non-TTY — staged locally")
                }
            }
            ConsentMode::Always => {
                if (wants_tier2 && !consent.include_surface) || has_scan_hit {
                    if is_tty {
                        should_prompt = true;
                        None
                    } else {
                        Some("unattended `always` failed closed or lacked `--include-surface` — staged locally")
                    }
                } else {
                    None
                }
            }
            ConsentMode::Local | ConsentMode::Never => unreachable!(),
        }
    };

    if let Some(reason) = stage_reason {
        let p = write_staged(project_dir, &staged)?;
        if let Some(mut m) = maybe_meta {
            seal_session(project_dir, &mut m)?;
        }
        println!("{reason}.\nStaged at {}", p.display());
        return Ok(());
    }
    if should_prompt {
        println!("{}", serde_json::to_string_pretty(&staged.payload).unwrap());
        if !prompt_dev_tty("Send this feedback payload? [y/N] ")? {
            let p = write_staged(project_dir, &staged)?;
            println!("Cancelled; staged at {}", p.display());
            return Ok(());
        }
    }
    if let Some(mut m) = maybe_meta {
        seal_session(project_dir, &mut m)?;
    }

    let endpoint = collector_endpoint(first_flag(&flags, "--endpoint").as_deref());
    let url = format!("{}/v2/diary", endpoint.trim_end_matches('/'));
    let body = serde_json::to_vec(&staged.payload).map_err(|e| e.to_string())?;
    let mut hdrs = vec![("Content-Type", "application/json")];
    if let Some(ref t) = token {
        hdrs.push(("X-Feedback-Token", t.as_str()));
    }
    let (status, resp_body) = match curl_request("POST", &url, &hdrs, Some(&body)) {
        Ok(res) if res.0 == 200 || res.0 == 201 => res,
        Ok((s, _)) if s == 429 || s >= 500 => {
            let outbox = feedback_root(project_dir).join("outbox");
            fs::create_dir_all(&outbox).map_err(|e| e.to_string())?;
            let sid = staged.payload["sessionId"].as_str().unwrap_or("session");
            let p = outbox.join(format!("{sid}.json"));
            fs::write(&p, serde_json::to_vec_pretty(&staged).map_err(|e| e.to_string())?)
                .map_err(|e| e.to_string())?;
            println!("Collector rate-limited/unavailable; queued in outbox at {}", p.display());
            return Ok(());
        }
        Ok((s, b)) => return Err(format!("collector rejected (HTTP {s}): {b}")),
        Err(e) => return Err(e),
    };
    let _ = status;
    let parsed: serde_json::Value = serde_json::from_str(&resp_body).map_err(|e| e.to_string())?;
    let id = parsed["id"].as_str().ok_or("missing id")?.to_owned();
    let delete_token = parsed["deleteToken"].as_str().ok_or("missing deleteToken")?.to_owned();
    let sent_path = feedback_root(project_dir).join("sent.json");
    let mut all: Vec<SentReceipt> = fs::read_to_string(&sent_path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    all.push(SentReceipt {
        id: id.clone(),
        delete_token,
        session_id: staged.payload["sessionId"].as_str().unwrap_or("").to_owned(),
        sent_at: now_rfc3339(),
        endpoint,
    });
    fs::write(&sent_path, serde_json::to_vec_pretty(&all).unwrap()).map_err(|e| e.to_string())?;
    println!("Sent feedback diary {id} (delete anytime: ibex3c feedback delete {id})");
    Ok(())
}

fn cmd_delete(project_dir: &Path, args: &[String]) -> Result<(), String> {
    let (flags, pos) = parse_args(args, &[])?;
    let id = pos.first().ok_or("usage: ibex3c feedback delete <id>")?;
    let sent_path = feedback_root(project_dir).join("sent.json");
    let all: Vec<SentReceipt> = fs::read_to_string(&sent_path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    let rec = all.iter().find(|r| r.id == *id).ok_or_else(|| format!("no stored receipt for `{id}`"))?;
    let ep = first_flag(&flags, "--endpoint").unwrap_or_else(|| rec.endpoint.clone());
    let url = format!("{}/v2/diary/{id}", ep.trim_end_matches('/'));
    let (status, body) = curl_request("DELETE", &url, &[("X-Delete-Token", rec.delete_token.as_str())], None)?;
    if status != 200 && status != 204 {
        return Err(format!("delete rejected (HTTP {status}): {body}"));
    }
    let rem: Vec<SentReceipt> = all.into_iter().filter(|r| r.id != *id).collect();
    let _ = fs::write(&sent_path, serde_json::to_vec_pretty(&rem).unwrap());
    println!("Deleted feedback diary `{id}`.");
    Ok(())
}
