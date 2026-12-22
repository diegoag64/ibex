//! @ref LLP 0019.004#7-delivery-and-evidence — the compatibility suite measures trusted Node programs.
pub(crate) fn trusted(mut command: std::process::Command) -> std::process::Command {
    command.arg("--allow-all");
    command
}

// A trusted CLI adopts inherited descriptors. Snapshot tests must start without
// the runner's open files so only the fixture can prevent snapshot capture.
#[allow(dead_code)] // Not every integration test binary builds snapshots.
pub(crate) fn snapshot() -> std::process::Command {
    let command = trusted(std::process::Command::new(env!("CARGO_BIN_EXE_ibex")));
    #[cfg(unix)]
    let mut command = command;
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let Ok(entries) =
            std::fs::read_dir("/dev/fd").or_else(|_| std::fs::read_dir("/proc/self/fd"))
        else {
            return command;
        };
        let fds: Vec<i32> = entries
            .map(|entry| entry.unwrap().file_name())
            .filter_map(|name| name.to_str()?.parse().ok())
            .filter(|&fd| fd > 2)
            .collect();
        // SAFETY: only async-signal-safe fcntl calls in the child. An enumerated
        // descriptor may already be closed, including the directory itself.
        unsafe {
            command.pre_exec(move || {
                for &fd in &fds {
                    if libc::fcntl(fd, libc::F_GETFD) == 0
                        && libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) < 0
                    {
                        return Err(std::io::Error::last_os_error());
                    }
                }
                Ok(())
            });
        }
    }
    command
}
