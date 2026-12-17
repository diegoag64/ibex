//! Standalone hosts and their launch policy.
//! Opt-in standalone single-file TypeScript CLI runtime (`ibex-stub`) and unified developer CLI (`ibex`).
//!
//! Links **0 bytes** into `ibex-vm`, `ibex-cli`, `ibex-web-core`, or `ibex-aot-rt`.
//!
//! @ref LLP 0019#3-target-architecture-prebuilt-ibc-stubs--bundler-frontend — prebuilt stub + trailer packager

#[cfg(feature = "builder")]
pub mod bundler;
pub mod capabilities;
pub mod function_text;
pub mod host;
#[cfg(feature = "builder")]
pub mod native_resolver;
#[cfg(feature = "builder")]
pub mod stubs_fetch;
pub mod trailer;
pub mod vfs;

// @ref LLP 0019.003#31-paths — the URL port ships in the source CLI and
// the packaged stub. Compiling JS strips source comments from both.
#[used]
static NODE_URL_NOTICE: [u8; include_bytes!("../js/cli_url.LICENSE").len()] =
    *include_bytes!("../js/cli_url.LICENSE");

/// Re-export `host` as `cli_host` for ergonomic imports.
pub use host as cli_host;

/// Node built-in specifiers supported by the Tier 1 CLI host (`ibex-stub`).
pub const SUPPORTED_NODE_BUILTINS: &[&str] = &[
    "node:_http_agent",
    "node:_http_common",
    "node:assert",
    "node:assert/strict",
    "node:async_hooks",
    "node:buffer",
    "node:child_process",
    #[cfg(unix)]
    "node:cluster",
    "node:console",
    "node:constants",
    "node:crypto",
    "node:dgram",
    "node:diagnostics_channel",
    #[cfg(unix)]
    "node:dns",
    #[cfg(unix)]
    "node:dns/promises",
    "node:domain",
    "node:events",
    "node:fs",
    "node:fs/promises",
    "node:http",
    "node:http2",
    "node:https",
    "node:module",
    "node:net",
    "node:os",
    "node:path",
    "node:path/posix",
    "node:path/win32",
    "node:perf_hooks",
    "node:process",
    "node:punycode",
    "node:querystring",
    "node:readline",
    "node:readline/promises",
    "node:sqlite",
    "node:stream",
    "node:stream/consumers",
    "node:stream/promises",
    "node:stream/web",
    "node:string_decoder",
    "node:sys",
    "node:test",
    "node:test/reporters",
    "node:timers",
    "node:timers/promises",
    "node:tls",
    "node:tty",
    "node:url",
    "node:util",
    "node:util/types",
    "node:v8",
    "node:worker_threads",
    "node:zlib",
];

// @ref LLP 0019.003#3-built-in-identity-and-discovery — reserve even unsupported Node names.
// Node v26.7.0 module.builtinModules excluding the prefix-only entries.
pub(crate) const ALL_NODE_BARE: &[&str] = &[
    "_http_agent",
    "_http_client",
    "_http_common",
    "_http_incoming",
    "_http_outgoing",
    "_http_server",
    "_tls_common",
    "_tls_wrap",
    "assert",
    "assert/strict",
    "async_hooks",
    "buffer",
    "child_process",
    "cluster",
    "console",
    "constants",
    "crypto",
    "dgram",
    "diagnostics_channel",
    "dns",
    "dns/promises",
    "domain",
    "events",
    "fs",
    "fs/promises",
    "http",
    "http2",
    "https",
    "inspector",
    "inspector/promises",
    "module",
    "net",
    "os",
    "path",
    "path/posix",
    "path/win32",
    "perf_hooks",
    "process",
    "punycode",
    "querystring",
    "readline",
    "readline/promises",
    "repl",
    "stream",
    "stream/consumers",
    "stream/promises",
    "stream/web",
    "string_decoder",
    "sys",
    "timers",
    "timers/promises",
    "tls",
    "trace_events",
    "tty",
    "url",
    "util",
    "util/types",
    "v8",
    "vm",
    "wasi",
    "worker_threads",
    "zlib",
];

/// Normalize reserved specifiers without claiming that the host implements them.
pub fn normalize_node_specifier(spec: &str) -> Option<String> {
    if spec.starts_with("node:") {
        Some(spec.to_owned())
    } else if ALL_NODE_BARE.contains(&spec) {
        Some(format!("node:{spec}"))
    } else {
        None
    }
}
