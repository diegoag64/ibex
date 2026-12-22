//! @ref LLP 0019.004#3-who-can-grant — only the trusted launch prefix selects authority.
use super::*;
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    version: u32,
    grants: Vec<Grant>,
}
#[derive(Deserialize)]
#[serde(tag = "op", deny_unknown_fields)]
enum Grant {
    #[serde(rename = "fs.read")]
    Read {
        file: Option<String>,
        tree: Option<String>,
    },
    #[serde(rename = "fs.write")]
    Write {
        file: Option<String>,
        tree: Option<String>,
    },
    #[serde(rename = "fs.lockDir")]
    LockDir { path: String },
    #[serde(rename = "module.load")]
    Import { tree: String },
    #[serde(rename = "env.read")]
    Env { name: String },
    #[serde(rename = "net.fetch")]
    Fetch { origin: String },
    #[serde(rename = "net.connect")]
    Connect { address: String },
    #[serde(rename = "net.listen")]
    Listen { address: String },
    #[serde(rename = "stdin")]
    Stdin {},
    #[serde(rename = "signal.watch")]
    SignalWatch {},
    #[serde(rename = "os.query")]
    OsQuery { name: String },
    #[serde(rename = "worker")]
    Worker {},
}
fn path(file: Option<String>, tree: Option<String>) -> Result<(String, bool), String> {
    match (file, tree) {
        (Some(f), None) if !f.ends_with('/') => Ok((f, false)),
        (None, Some(d)) => Ok((d, true)),
        _ => Err("provide exactly one file or tree".into()),
    }
}
fn endpoint(s: &str) -> Result<SocketAddr, String> {
    let addr = s
        .parse::<SocketAddr>()
        .map_err(|_| "expected literal IP:port")?;
    if addr.ip().is_unspecified()
        || addr.ip().is_multicast()
        || addr.ip().to_canonical().is_unspecified()
    {
        return Err("invalid endpoint".into());
    }
    Ok(addr)
}
impl Policy {
    fn add(&mut self, grant: Grant, ceiling: Option<&Policy>) -> Result<(), String> {
        use files::Right;
        match grant {
            Grant::Stdin {} => self.stdin = true,
            Grant::SignalWatch {} => self.signal_watch = true,
            Grant::OsQuery { name }
                if cfg!(any(target_os = "linux", target_os = "macos"))
                    && matches!(name.as_str(), "release" | "hostname") =>
            {
                self.os_queries.insert(name);
            }
            Grant::Worker {} if cfg!(feature = "workers") => self.worker = true,
            Grant::Env { name } if !name.is_empty() && !name.contains(['=', '\0', '*']) => {
                self.env.insert(name);
            }
            Grant::Read { file, tree } => {
                let (p, t) = path(file, tree)?;
                self.grant(&p, t, Right::Read, ceiling)?;
            }
            Grant::Write { file, tree } => {
                let (p, t) = path(file, tree)?;
                self.grant(&p, t, Right::Write, ceiling)?;
            }
            Grant::LockDir { path } if !path.ends_with('/') => {
                self.grant(&path, false, Right::LockDir, ceiling)?;
            }
            Grant::Import { tree } => self.grant(&tree, true, Right::Import, ceiling)?,
            Grant::Listen { address } if cfg!(feature = "net") => {
                self.listen.insert(endpoint(&address)?);
            }
            Grant::Connect { address } if cfg!(feature = "net") => {
                self.connect.insert(endpoint(&address)?);
            }
            Grant::Fetch { origin } if cfg!(feature = "net") => {
                let raw = origin
                    .strip_prefix("https://")
                    .ok_or("expected https origin")?;
                let (host, port) = match raw.split_once(':') {
                    Some((h, p)) => (h, p.parse::<u16>().map_err(|_| "invalid HTTPS port")?),
                    None => (raw, 443),
                };
                if port == 0
                    || host.split('.').any(|s| {
                        s.is_empty()
                            || s.len() > 63
                            || s.starts_with('-')
                            || s.ends_with('-')
                            || !s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                    })
                {
                    return Err("invalid HTTPS origin".into());
                }
                self.fetch.insert((host.to_ascii_lowercase(), port));
            }
            _ => return Err("invalid or unavailable grant".into()),
        }
        Ok(())
    }
}
fn narrow(s: &str) -> Result<Grant, String> {
    if s == "--allow-stdin" {
        return Ok(Grant::Stdin {});
    }
    if s == "--allow-signal-watch" {
        return Ok(Grant::SignalWatch {});
    }
    if s == "--allow-worker" {
        return Ok(Grant::Worker {});
    }
    let (name, v) = s
        .split_once('=')
        .ok_or("expected explicit --allow-NAME=VALUE")?;
    let pair = || {
        if v.ends_with('/') {
            (None, Some(v.into()))
        } else {
            (Some(v.into()), None)
        }
    };
    Ok(match name {
        "--allow-lock-dir" => Grant::LockDir { path: v.into() },
        "--allow-os" => Grant::OsQuery { name: v.into() },
        "--allow-import" => Grant::Import { tree: v.into() },
        "--allow-read" => {
            let (file, tree) = pair();
            Grant::Read { file, tree }
        }
        "--allow-write" => {
            let (file, tree) = pair();
            Grant::Write { file, tree }
        }
        "--allow-env" => Grant::Env { name: v.into() },
        "--allow-fetch" => Grant::Fetch { origin: v.into() },
        "--allow-connect" => Grant::Connect { address: v.into() },
        "--allow-listen" => Grant::Listen { address: v.into() },
        _ => return Err("unknown grant".into()),
    })
}

fn document(bytes: &[u8]) -> Result<Vec<Grant>, String> {
    let doc: Document =
        serde_json::from_slice(bytes).map_err(|e| format!("invalid grant policy: {e}"))?;
    if doc.version != 1 {
        return Err("unsupported grant version".into());
    }
    Ok(doc.grants)
}

/// A trusted launch choice. Parse before building the VM or loading application code.
pub struct Launch {
    policy: Option<Policy>,
    pub package: bool,
}
impl Launch {
    pub fn parse(args: &mut Vec<String>) -> Result<Self, String> {
        let mut policy = Policy::default();
        let mut full = false;
        let mut restricted = false;
        let mut file = None;
        let mut flags = Vec::new();
        let mut report = None;
        let mut package = false;
        let start = usize::from(args.first().is_some_and(|s| s == "run" || s == "build"));
        let mut end = start;
        for arg in &args[start..] {
            match arg.as_str() {
                "--allow-all" if !full => full = true,
                "--restricted" => restricted = true,
                "--package" => {
                    package = true;
                    end += 1;
                    break;
                }
                s if s.starts_with("--grants=") && file.is_none() => file = Some(&s[9..]),
                s if s.starts_with("--grant-report-fd=")
                    || s.starts_with("--grant-report-distinct-fd=") =>
                {
                    if report.is_some() {
                        return Err("choose one grant report descriptor".into());
                    }
                    report = s.split_once('=');
                }
                s if s.starts_with("--allow-") => flags.push(narrow(s)?),
                _ => break,
            }
            end += 1;
        }
        restricted |= file.is_some() || !flags.is_empty() || report.is_some();
        if full && restricted || file.is_some() && !flags.is_empty() {
            return Err("conflicting authority options".into());
        }
        if let Some((option, s)) = report {
            #[cfg(unix)]
            {
                use std::os::fd::FromRawFd;
                let fd = s
                    .parse::<i32>()
                    .ok()
                    .filter(|&n| n >= 3)
                    .ok_or("invalid report fd")?;
                // SAFETY: duplicate a launcher-owned output before opening any grant paths.
                let copy = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 3) };
                if copy < 0 {
                    return Err("missing report fd".into());
                }
                let f = unsafe { File::from_raw_fd(copy) };
                if unsafe { libc::fcntl(copy, libc::F_GETFL) } & libc::O_ACCMODE == libc::O_RDONLY {
                    return Err("report fd is read-only".into());
                }
                policy.report = Some(Arc::new(Report::new(
                    f,
                    option == "--grant-report-distinct-fd",
                )));
            }
            #[cfg(not(unix))]
            return Err(format!("unsupported report fd {option}={s}"));
        }
        if let Some(p) = file {
            flags = document(&std::fs::read(p).map_err(|e| e.to_string())?)?;
        }
        for g in flags {
            policy.add(g, None)?;
        }
        args.drain(start..end);
        Ok(Self {
            policy: (!full).then_some(policy),
            package,
        })
    }
    /// @ref LLP 0019.004#3-who-can-grant — let a supervisor select the
    /// maximum authority, then grant only a requested subset. The caller
    /// still selects the entry, package mode and private reporting channel.
    /// The request is data, never a pathname or a second CLI.
    pub fn delegate(&self, request: &[u8]) -> Result<Self, String> {
        let bound = self
            .policy
            .as_ref()
            .ok_or("delegation requires a restricted ceiling")?;
        let mut child = Policy {
            report: bound.report.clone(),
            ..Policy::default()
        };
        for grant in document(request)? {
            child.add(grant, Some(bound))?;
        }
        if child.stdin && !bound.stdin
            || child.signal_watch && !bound.signal_watch
            || !child.os_queries.is_subset(&bound.os_queries)
            || child.worker && !bound.worker
            || !child.env.is_subset(&bound.env)
            || !child.listen.is_subset(&bound.listen)
            || !child.connect.is_subset(&bound.connect)
            || !child.fetch.is_subset(&bound.fetch)
        {
            return Err("request outside host ceiling".into());
        }
        Ok(Self {
            policy: Some(child),
            package: self.package,
        })
    }
    pub fn empty(&self) -> bool {
        self.policy.as_ref().is_none_or(|p| {
            p.paths.is_empty()
                && p.env.is_empty()
                && !p.stdin
                && !p.signal_watch
                && p.os_queries.is_empty()
                && !p.worker
                && p.listen.is_empty()
                && p.connect.is_empty()
                && p.fetch.is_empty()
                && p.report.is_none()
        })
    }
    pub fn limited(&self) -> bool {
        self.policy.is_some()
    }
    pub fn activate(mut self, entry: Option<&Path>) -> Result<(), String> {
        if let Some(mut policy) = self.policy.take() {
            if let Some(entry) = entry {
                policy.grant(
                    entry.to_str().ok_or("invalid entry")?,
                    false,
                    files::Right::Entry,
                    None,
                )?;
            }
            install(Arc::new(policy))?;
        } else {
            allow_all()?;
        }
        Ok(())
    }
}

#[cfg(all(test, unix))]
#[test]
fn supervisor_selects_only_requested_rights_on_the_original_directory() {
    use std::{fs, io::Read};
    let d = tempfile::tempdir().unwrap();
    let root = d.path().join("project");
    fs::create_dir(&root).unwrap();
    fs::write(root.join("input"), "original").unwrap();
    let ceiling = Launch::parse(&mut vec![
        format!("--allow-read={}/", root.display()),
        "--allow-env=LANG".into(),
    ])
    .unwrap();
    fs::rename(&root, d.path().join("saved")).unwrap();
    fs::create_dir(&root).unwrap();
    fs::write(root.join("input"), "replacement").unwrap();
    let request = |op: &str, file: &str| {
        serde_json::to_vec(&serde_json::json!({
            "version":1, "grants":[{"op":op, "file":root.join(file)}]
        }))
        .unwrap()
    };
    let selected = ceiling
        .delegate(&request("fs.read", "input"))
        .unwrap()
        .policy
        .unwrap();
    let mut data = String::new();
    selected
        .open(root.join("input").to_str().unwrap(), libc::O_RDONLY, 0)
        .unwrap()
        .read_to_string(&mut data)
        .unwrap();
    assert_eq!(data, "original");
    assert!(!selected.allows_env("LANG"));
    assert!(
        selected
            .open(root.to_str().unwrap(), libc::O_RDONLY, 0)
            .is_err()
    );
    for (flag, grant) in [
        (
            "--allow-signal-watch",
            serde_json::json!({"op":"signal.watch"}),
        ),
        (
            "--allow-os=release",
            serde_json::json!({"op":"os.query","name":"release"}),
        ),
    ] {
        let req = serde_json::to_vec(&serde_json::json!({"version":1, "grants":[grant]})).unwrap();
        assert!(ceiling.delegate(&req).is_err());
        let granted = Launch::parse(&mut vec![flag.into()]).unwrap();
        assert!(
            granted
                .delegate(br#"{"version":1,"grants":[{"op":"os.query","name":"hostname"}]}"#)
                .is_err()
        );
        assert!(!granted.delegate(&req).unwrap().empty());
        assert!(
            granted
                .delegate(br#"{"version":1,"grants":[]}"#)
                .unwrap()
                .empty()
        );
    }
    assert!(ceiling.delegate(&request("fs.write", "input")).is_err());
    assert!(ceiling.delegate(&request("fs.read", "../other")).is_err());
    assert!(
        ceiling
            .delegate(br#"{"version":1,"grants":[{"op":"env.read","name":"HOME"}]}"#)
            .is_err()
    );
}

#[cfg(all(test, unix))]
#[test]
fn delegated_lock_slot_stays_with_its_original_parent() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("home");
    std::fs::create_dir(&root).unwrap();
    let name = root.join("state.lock");
    let grant = |path: &Path| {
        serde_json::to_vec(&serde_json::json!({
            "version":1, "grants":[{"op":"fs.lockDir", "path":path}]
        }))
        .unwrap()
    };
    let ceiling = Launch::parse(&mut vec![format!("--allow-lock-dir={}", name.display())]).unwrap();
    std::fs::rename(&root, dir.path().join("saved")).unwrap();
    std::fs::create_dir(&root).unwrap();
    assert!(ceiling.delegate(&grant(&root.join("other.lock"))).is_err());
    let child = ceiling.delegate(&grant(&name)).unwrap().policy.unwrap();
    let path = name.to_str().unwrap();
    child.create_lock_dir(path, 0o777).unwrap();
    assert!(dir.path().join("saved/state.lock").is_dir());
    assert!(!name.exists());
    child.remove_lock_dir(path).unwrap();
}
