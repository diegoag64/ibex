//! @ref LLP 0019.004#7-delivery-and-evidence — the compatibility suite measures trusted Node programs.
pub(crate) fn trusted(mut command: std::process::Command) -> std::process::Command {
    command.arg("--allow-all");
    command
}
