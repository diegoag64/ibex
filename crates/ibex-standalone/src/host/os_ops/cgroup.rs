//! @ref LLP 0019.003#3-built-in-identity-and-discovery — read the process's
//! memory controller on demand. Container limits can change after startup.
use std::path::{Component, Path};

#[cfg(target_os = "linux")]
pub(super) fn memory() -> Option<(u64, Option<u64>)> {
    let groups = std::fs::read_to_string("/proc/self/cgroup").ok()?;
    sample(&groups, |path| std::fs::read_to_string(path).ok())
}

fn sample(groups: &str, read: impl Fn(&Path) -> Option<String>) -> Option<(u64, Option<u64>)> {
    let group = |unified| {
        groups.lines().find_map(|line| {
            let (id, entry) = line.split_once(':')?;
            let (controllers, dir) = entry.split_once(':')?;
            let matches = if unified {
                id == "0" && controllers.is_empty()
            } else {
                controllers.split(',').any(|name| name == "memory")
            };
            matches.then_some(dir)
        })
    };
    let (path, root, high, max, current) = if let Some(dir) = group(false) {
        (
            dir,
            "/sys/fs/cgroup/memory",
            "memory.soft_limit_in_bytes",
            "memory.limit_in_bytes",
            "memory.usage_in_bytes",
        )
    } else {
        (
            group(true)?,
            "/sys/fs/cgroup",
            "memory.high",
            "memory.max",
            "memory.current",
        )
    };
    let root = Path::new(root);
    let dir = Path::new(path.strip_prefix('/')?);
    if !dir.components().all(|c| matches!(c, Component::Normal(_))) {
        return None;
    }
    let number = |path: &Path| match read(path)?.trim() {
        "max" => Some(u64::MAX),
        n => n.parse().ok(),
    };
    let limits = |dir: &Path| {
        let ceiling = number(&dir.join(high))?.min(number(&dir.join(max))?);
        // The v1 unlimited value is LONG_MAX rounded down to a page.
        let ceiling = if ceiling >= i64::MAX as u64 - 65535 {
            u64::MAX
        } else {
            ceiling
        };
        Some((ceiling, number(&dir.join(current))))
    };
    // A mount scoped to the container may already start at our group.
    limits(&root.join(dir)).or_else(|| limits(root))
}

#[test]
fn select_controller_and_keep_usage_in_the_same_group() {
    let read = |path: &Path| {
        Some(
            match path.to_str()? {
                "/sys/fs/cgroup/jobs/memory.high" => "16384\n",
                "/sys/fs/cgroup/jobs/memory.max" => "max",
                "/sys/fs/cgroup/jobs/memory.current" => "10240",
                "/sys/fs/cgroup/memory/memory.soft_limit_in_bytes" => "9223372036854771712",
                "/sys/fs/cgroup/memory/memory.limit_in_bytes" => "8192",
                "/sys/fs/cgroup/memory/memory.usage_in_bytes" => "8193",
                _ => return None,
            }
            .to_owned(),
        )
    };
    assert_eq!(sample("0::/jobs", read), Some((16384, Some(10240))));
    assert_eq!(
        sample("2:cpu,memory:/other\n0::/jobs", read),
        Some((8192, Some(8193)))
    );
    assert_eq!(sample("0::/../jobs", |_| panic!("outside the mount")), None);
    assert_eq!(sample("3:cpu:/jobs", read), None);
}
