//! @ref LLP 0019.006#3-private-denial-reports — keep late denials visible under probe traffic.
use std::{collections::BTreeSet, fs::File, io::Write, sync::Mutex};

const LIMIT: usize = 256;
const GROUPS: [&str; 5] = ["env.read", "fs.read", "fs.write", "module.load", "other"];
const RESERVED: usize = 8;

pub(super) struct Report {
    pub(super) distinct: bool,
    out: Mutex<(File, Budget)>,
}

enum Budget {
    Events(usize),
    Distinct {
        seen: BTreeSet<(String, String, bool)>,
        counts: [usize; GROUPS.len()],
    },
}

impl Report {
    #[cfg(unix)]
    pub(super) fn new(file: File, distinct: bool) -> Self {
        let budget = if distinct {
            Budget::Distinct {
                seen: BTreeSet::new(),
                counts: [0; GROUPS.len()],
            }
        } else {
            Budget::Events(0)
        };
        Self {
            distinct,
            out: Mutex::new((file, budget)),
        }
    }

    pub(super) fn record(&self, op: &str, raw: &str) {
        let Ok(mut out) = self.out.lock() else { return };
        let (file, budget) = &mut *out;
        if let Budget::Events(count) = budget {
            if *count > LIMIT {
                return;
            }
            *count += 1;
            if *count > LIMIT {
                let _ = writeln!(file, r#"{{"event":"truncated"}}"#);
                return;
            }
        }
        let prefix = raw.split(['?', '#']).next().unwrap_or("");
        let target = if prefix.contains("://") || prefix.contains('@') {
            "[redacted]".to_owned()
        } else {
            prefix.chars().take(384).collect::<String>()
        };
        let lossy = target != raw;
        if let Budget::Distinct { seen, counts } = budget {
            let group = GROUPS
                .iter()
                .position(|&name| op == name)
                .unwrap_or(GROUPS.len() - 1);
            // LIMIT+1 marks a group that has already reported overflow.
            if counts[group] > LIMIT {
                return;
            }
            let key = (op.to_owned(), target.clone(), lossy);
            if seen.contains(&key) {
                return;
            }
            let held: usize = counts.iter().map(|&n| RESERVED.saturating_sub(n)).sum();
            if counts[group] >= RESERVED && seen.len() + held >= LIMIT {
                counts[group] = LIMIT + 1;
                let event = serde_json::json!({"event":"truncated", "group":GROUPS[group]});
                let _ = writeln!(file, "{event}");
                return;
            }
            counts[group] += 1;
            seen.insert(key);
        }
        let mut event = serde_json::json!({"event":"denied","op":op,"target":target,"reason":"outside_grant","untrusted":true});
        if self.distinct && lossy {
            event["lossy"] = true.into();
        }
        let _ = writeln!(file, "{event}");
    }
}

#[cfg(all(test, unix))]
#[test]
fn file_heavy_reports_can_borrow_slots_and_still_bound_all_groups() {
    use std::io::{Read, Seek};

    let mut file = tempfile::tempfile().unwrap();
    let report = Report::new(file.try_clone().unwrap(), true);
    for op in [
        "fs.read",
        "module.load",
        "fs.write",
        "process.control",
        "env.read",
    ] {
        for i in 0..300 {
            report.record(op, &format!("request{i}"));
        }
    }
    file.rewind().unwrap();
    let mut text = String::new();
    file.read_to_string(&mut text).unwrap();
    let events: Vec<serde_json::Value> = text
        .lines()
        .map(|s| serde_json::from_str(s).unwrap())
        .collect();
    assert_eq!(events.len(), LIMIT + GROUPS.len());
    assert_eq!(events.iter().filter(|e| e["op"] == "fs.read").count(), 224);
    for group in GROUPS {
        assert_eq!(events.iter().filter(|e| e["group"] == group).count(), 1);
    }
}
