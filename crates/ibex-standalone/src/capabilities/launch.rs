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
    fn add(&mut self, grant: Grant) -> Result<(), String> {
        use files::Right;
        match grant {
            Grant::Stdin {} => self.stdin = true,
            Grant::Worker {} if cfg!(feature = "workers") => self.worker = true,
            Grant::Env { name } if !name.is_empty() && !name.contains(['=', '\0', '*']) => {
                self.env.insert(name);
            }
            Grant::Read { file, tree } => {
                let (p, t) = path(file, tree)?;
                self.grant(&p, t, Right::Read)?;
            }
            Grant::Write { file, tree } => {
                let (p, t) = path(file, tree)?;
                self.grant(&p, t, Right::Write)?;
            }
            Grant::Import { tree } => self.grant(&tree, true, Right::Import)?,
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
                s if s.starts_with("--grant-report-fd=") && report.is_none() => {
                    report = Some(&s[18..])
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
        if let Some(s) = report {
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
                policy.report = Some(Mutex::new((f, 0)));
            }
            #[cfg(not(unix))]
            return Err(format!("unsupported report fd {s}"));
        }
        if let Some(p) = file {
            let doc: Document =
                serde_json::from_slice(&std::fs::read(p).map_err(|e| e.to_string())?)
                    .map_err(|e| format!("invalid grant policy: {e}"))?;
            if doc.version != 1 {
                return Err("unsupported grant version".into());
            }
            flags = doc.grants;
        }
        for g in flags {
            policy.add(g)?;
        }
        args.drain(start..end);
        Ok(Self {
            policy: (!full).then_some(policy),
            package,
        })
    }
    pub fn empty(&self) -> bool {
        self.policy.as_ref().is_none_or(|p| {
            p.paths.is_empty()
                && p.env.is_empty()
                && !p.stdin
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
                )?;
            }
            install(Arc::new(policy))?;
        } else {
            allow_all()?;
        }
        Ok(())
    }
}
