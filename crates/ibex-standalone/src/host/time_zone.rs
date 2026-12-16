//! @ref LLP 0019.003#3-built-in-identity-and-discovery — resolve time zones
//! in the standalone host. Never mutate the OS environment to change a zone.
use ibex_vm::host::{HostTimeZone, TimeZone};
use jiff::{Timestamp, tz::TimeZone as Zone};
use std::sync::Arc;

#[derive(Debug)]
struct Local(Zone);

fn named(name: &str) -> Option<Zone> {
    if name.is_empty() || name.len() > 255 || name.split('/').any(|s| matches!(s, "" | "." | ".."))
    {
        return None;
    }
    Zone::get(name)
        .ok()
        .filter(|zone| zone.iana_name().is_some())
}

fn system_zone() -> Zone {
    // After 'delete process.env.TZ' the original OS variable may still exist.
    // Prefer the system's own link and never consult a user-provided path.
    #[cfg(unix)]
    if let Ok(link) = std::fs::read_link("/etc/localtime")
        && let Some((_, name)) = link.to_str().and_then(|s| s.rsplit_once("zoneinfo/"))
        && let Some(zone) = named(name)
    {
        return zone;
    }
    if std::env::var_os("TZ").is_none() {
        return Zone::system();
    }
    Zone::UTC
}

pub(super) fn update(vm: &mut ibex_vm::Vm, name: Option<&str>) {
    let zone = Arc::new(Local(match name {
        None => system_zone(),
        Some(s) => named(s.strip_prefix(':').unwrap_or(s)).unwrap_or(Zone::UTC),
    }));
    if let Some(shared) = &vm.host_env.time_zone {
        shared.replace(zone);
    } else {
        vm.host_env.time_zone = Some(HostTimeZone::new(zone));
    }
}

impl TimeZone for Local {
    fn name(&self) -> &str {
        match self.0.iana_name() {
            Some("Etc/UTC" | "Etc/GMT" | "GMT") | None => "UTC",
            Some(name) => name,
        }
    }

    fn offset_seconds(&self, utc_ms: i64) -> i32 {
        Timestamp::from_millisecond(utc_ms)
            .map(|ts| self.0.to_offset(ts).seconds())
            .unwrap_or(0)
    }

    fn local_offset_seconds(&self, wall_ms: i64) -> i32 {
        let Ok(wall) = Timestamp::from_millisecond(wall_ms) else {
            return 0;
        };
        // Compatible disambiguation picks the earlier instant on a fold and
        // advances by the length of a gap, including non-hour transitions.
        let civil = Zone::UTC.to_datetime(wall);
        self.0
            .to_timestamp(civil)
            .map(|utc| ((wall_ms - utc.as_millisecond()) / 1000) as i32)
            .unwrap_or(0)
    }

    fn display_name(&self, utc_ms: i64) -> String {
        if self.name() == "UTC" {
            return "Coordinated Universal Time".into();
        }
        Timestamp::from_millisecond(utc_ms)
            .map(|ts| self.0.to_offset_info(ts).abbreviation().to_string())
            .unwrap_or_else(|_| "UTC".into())
    }

    fn lookup(&self, name: &str) -> Option<Arc<dyn TimeZone>> {
        Some(Arc::new(Local(named(name)?)))
    }
}
