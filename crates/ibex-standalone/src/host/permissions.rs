//! @ref LLP 0019.004#5-where-to-enforce — classify native effects before dispatch.
use super::*;
use crate::capabilities::{Policy, denied};

pub(super) fn guard(
    vm: &mut Vm,
    p: &Policy,
    args: &[Value],
    op: u16,
) -> Option<Result<Value, Value>> {
    use proc_ops::*;
    let permission = match op {
        OP_GET_ENV_PAIRS if !args.is_empty() => {
            if args[0].is_string() {
                let key = vm.format_value(args[0]);
                if !p.allows_env(&key) {
                    p.record("env.read", &key);
                }
            }
            return Some(Ok(Value::UNDEFINED));
        }
        OP_PID => return Some(Ok(Value::from_f64(0.))),
        OP_IS_TTY => return Some(Ok(Value::from_bool(false))),
        OP_TIME_ZONE => return Some(Ok(Value::UNDEFINED)),
        OP_READ_STDIN_ALL | OP_STDIN_START if !p.stdin => "stdin",
        // @ref LLP 0019.004#4-what-a-grant-buys — receive signals without kill or TTY control.
        OP_SIGNAL_WATCH if p.signal_watch => return None,
        // @ref LLP 0019.004#4-what-a-grant-buys — only the host's own redraw sink.
        OP_TUI_INVALIDATE
            if EMBEDDED_CONFIG.with_borrow(|cfg| {
                cfg.as_ref()
                    .is_some_and(|host| host.on_invalidate.is_some())
            }) =>
        {
            return None;
        }
        OP_CHDIR | OP_SIGNAL_WATCH | OP_STDIN_SET_RAW_MODE | OP_TUI_INVALIDATE | OP_RSS => {
            "process.control"
        }
        #[cfg(unix)]
        OP_GETUID..=OP_GETGROUPS | OP_UMASK | OP_KILL => "os.identity",
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        os_ops::QUERY => {
            if !p.os_queries.is_empty()
                && args.first().is_some_and(|v| {
                    v.is_string() && p.os_queries.contains(&vm.format_value_inert(*v))
                })
            {
                return None;
            }
            "os.query"
        }
        fs_watch::WATCH => "fs.watch",
        #[cfg(unix)]
        ipc::IPC => {
            return Some(Ok(if args.get(1).and_then(|v| v.as_f64()) == Some(0.) {
                Value::from_f64(-1.)
            } else {
                Value::from_bool(false)
            }));
        }
        child_ops::SPAWN_SYNC | child_ops::SPAWN..=child_ops::KILL => "process.spawn",
        #[cfg(feature = "sqlite")]
        70 => "sqlite.open",
        #[cfg(all(feature = "net", unix))]
        dns_ops::LOOKUP | dns_ops::QUERY_ID => "net.dns",
        #[cfg(feature = "net")]
        dgram_ops::OP => "net.udp",
        #[cfg(all(feature = "net", unix))]
        tcp_ops::ADOPT => "net.adopt",
        #[cfg(feature = "net")]
        http2_ops::CONNECT => "net.connect",
        _ => return None,
    };
    // @ref LLP 0019.006#3-private-denial-reports — identify the request without
    // collecting the result or coercing a guest object.
    let target = if p.distinct_report() {
        match op {
            OP_CHDIR => "chdir",
            OP_SIGNAL_WATCH => "signalWatch",
            OP_STDIN_SET_RAW_MODE => "setRawMode",
            OP_TUI_INVALIDATE => "tuiInvalidate",
            OP_RSS => "rss",
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            os_ops::QUERY => {
                let key = args
                    .first()
                    .filter(|v| v.is_string())
                    .map(|v| vm.format_value_inert(*v));
                match key.as_deref() {
                    Some(
                        name @ ("getPriority"
                        | "setPriority"
                        | "type"
                        | "release"
                        | "version"
                        | "machine"
                        | "hostname"
                        | "cpuUsage"
                        | "threadCpuUsage"
                        | "resourceUsage"
                        | "totalmem"
                        | "freemem"
                        | "availableMemory"
                        | "constrainedMemory"
                        | "uptime"
                        | "networkInterfaces"
                        | "sharedObjects"
                        | "userLimits"
                        | "glibcVersionRuntime"
                        | "cpus"
                        | "userInfo"
                        | "loadavg"),
                    ) => {
                        return Some(Err(denied(vm, permission, name)));
                    }
                    _ => "",
                }
            }
            _ => "",
        }
    } else {
        ""
    };
    Some(Err(denied(vm, permission, target)))
}

#[cfg(feature = "net")]
pub(super) fn endpoint(
    vm: &mut Vm,
    host: &str,
    port: u16,
    listen: bool,
    special: bool,
) -> Result<(), Value> {
    use std::net::{IpAddr, SocketAddr};
    if let Some(p) = crate::capabilities::current() {
        let grants = if listen { &p.listen } else { &p.connect };
        if special
            || !host
                .parse::<IpAddr>()
                .is_ok_and(|ip| grants.contains(&SocketAddr::new(ip, port)))
        {
            return Err(denied(
                vm,
                if listen { "net.listen" } else { "net.connect" },
                &format!("{host}:{port}"),
            ));
        }
    }
    Ok(())
}

#[cfg(feature = "net")]
pub(super) fn public(ip: std::net::IpAddr) -> bool {
    use std::net::IpAddr;
    match ip.to_canonical() {
        IpAddr::V4(v) => {
            let [a, b, c, _] = v.octets();
            !(v.is_private()
                || v.is_link_local()
                || v.is_loopback()
                || v.is_documentation()
                || a == 0
                || a >= 224
                || (a == 100 && (64..128).contains(&b))
                || (a == 198 && (18..=19).contains(&b))
                || (a == 192 && (b == 0 && c == 0 || b == 88 && c == 99)))
        }
        IpAddr::V6(v) => {
            let [a, b, ..] = v.segments();
            (0x2000..0x4000).contains(&a)
                && a != 0x2002
                && a != 0x3fff
                && !(a == 0x2001 && (b <= 0x1ff || b == 0xdb8))
        }
    }
}

// @ref LLP 0019.004#5-where-to-enforce — validate each hop before DNS.
// Only the checked numeric endpoint is handed to the transport.
#[cfg(feature = "net")]
pub(super) async fn fetch_peer<F, I>(
    policy: &Policy,
    uri: &hyper::Uri,
    method: &str,
    headers: &ibex_web_data::Headers,
    lookup: impl FnOnce() -> F,
) -> Result<std::net::SocketAddr, String>
where
    F: std::future::Future<Output = std::io::Result<I>>,
    I: Iterator<Item = std::net::SocketAddr>,
{
    let host = uri.host().unwrap_or_default().to_ascii_lowercase();
    let https = uri.scheme_str() == Some("https");
    let port = uri.port_u16().unwrap_or(if https { 443 } else { 80 });
    let target = format!("{host}:{port}");
    let forbidden = [
        "host",
        "upgrade",
        "connection",
        "proxy-authorization",
        "transfer-encoding",
        "content-length",
    ];
    if uri.authority().is_none_or(|a| a.as_str().contains('@'))
        || headers
            .raw_entries()
            .iter()
            .any(|(k, _)| forbidden.iter().any(|v| k.eq_ignore_ascii_case(v)))
        || method.eq_ignore_ascii_case("CONNECT")
    {
        return Err(policy.deny("net.fetch", &target).to_string());
    }
    // @ref LLP 0019.004#5-where-to-enforce — explicit TCP peers already
    // permit HTTP. A literal endpoint never needs an origin grant or DNS.
    if (https || uri.scheme_str() == Some("http"))
        && let Ok(addr) = target.parse::<std::net::SocketAddr>()
        && policy.connect.contains(&addr)
    {
        return Ok(addr);
    }
    if !https || !policy.fetch.contains(&(host, port)) {
        return Err(policy.deny("net.fetch", &target).to_string());
    }
    lookup()
        .await
        .map_err(|e| e.to_string())?
        .find(|addr| addr.port() == port && public(addr.ip()))
        .ok_or_else(|| policy.deny("net.address", &target).to_string())
}

#[cfg(all(test, feature = "net"))]
#[test]
fn fetch_checks_redirects_before_lookup_and_pins_each_answer() {
    let mut p = Policy::default();
    p.fetch.insert(("data.example".into(), 443));
    p.connect.insert("127.0.0.1:8080".parse().unwrap());
    p.connect.insert("[::1]:80".parse().unwrap());
    p.listen.insert("127.0.0.1:8081".parse().unwrap());
    let mut lookups = 0;
    let mut dials = vec![];
    let rt = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    for (url, answer) in [
        ("https://data.example/start", "93.184.216.34:443"),
        ("https://other.example/redirect", "93.184.216.34:443"),
        ("http://data.example/", "93.184.216.34:443"),
        ("https://data.example/next", "127.0.0.1:443"),
        ("https://data.example/next", "[::ffff:10.0.0.1]:443"),
        ("https://data.example/next", "[fe80::1]:443"),
        ("http://127.0.0.1:8080/", "93.184.216.34:8080"),
        ("http://[::1]/", "93.184.216.34:80"),
        ("http://127.0.0.1:8081/redirect", "127.0.0.1:8080"),
        ("http://localhost:8080/", "127.0.0.1:8080"),
        ("http://user@127.0.0.1:8080/", "127.0.0.1:8080"),
    ] {
        let result = rt.block_on(fetch_peer(
            &p,
            &url.parse().unwrap(),
            "GET",
            &ibex_web_data::Headers::new(),
            || {
                lookups += 1;
                std::future::ready(Ok(std::iter::once(answer.parse().unwrap())))
            },
        ));
        if let Ok(address) = result {
            dials.push(address.to_string());
        }
    }
    assert_eq!(lookups, 4);
    assert_eq!(dials, ["93.184.216.34:443", "127.0.0.1:8080", "[::1]:80"]);
}
