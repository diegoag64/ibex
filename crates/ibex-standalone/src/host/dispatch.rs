use super::*;

pub(super) fn dispatch_cli_host(
    vm: &mut Vm,
    this_val: Value,
    args: &[Value],
    op: u16,
) -> Result<Value, Value> {
    if let Some(policy) = crate::capabilities::current()
        && let Some(result) = permissions::guard(vm, &policy, args, op)
    {
        return result;
    }
    match op {
        strings::PATH_COMPONENTS => strings::path_components(vm, args),
        bytes::FLOAT => Ok(bytes::float(vm, args).unwrap_or(Value::UNDEFINED)),
        bytes::SWAP => bytes::swap(vm, args),
        bytes::REPEAT => bytes::repeat(vm, args),
        bytes::VALID => bytes::valid(vm, args),
        bytes::ENCODE => bytes::encode(vm, args),
        bytes::DECODE => bytes::decode(vm, args),
        bytes::COMPARE => Ok(bytes::compare(vm, args).unwrap_or(Value::UNDEFINED)),
        bytes::FIND => Ok(bytes::find(vm, args).unwrap_or(Value::UNDEFINED)),
        bytes::UTF8_LENGTH => Ok(args
            .first()
            .and_then(|&v| bytes::utf8_length(vm, v))
            .unwrap_or(Value::UNDEFINED)),
        strings::NORMALIZE => strings::normalize(vm, this_val, args),
        #[cfg(feature = "intl")]
        strings::COLLATE => strings::collate(vm, args),
        #[cfg(feature = "intl")]
        strings::SEGMENT => strings::segment(vm, args),
        constants::OP_CONSTANTS => constants::get(vm, args),
        ports::OP => ports::dispatch(vm, args),
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        os_ops::QUERY => os_ops::dispatch(vm, args),
        fs_watch::WATCH => fs_watch::dispatch(vm, args),
        #[cfg(unix)]
        ipc::IPC => ipc::dispatch(vm, args),
        child_ops::SPAWN_SYNC | child_ops::SPAWN..=child_ops::KILL => child_ops::dispatch(vm, args, op),
        1..=9 | 22..=23 | 29..=35 | 45..=46 | 48
        | proc_ops::OP_INSPECT | proc_ops::OP_INSPECT_HOOK | proc_ops::OP_NATIVE_ERROR
        | proc_ops::OP_IS_PROXY | proc_ops::OP_COLLECTION
        | proc_ops::OP_VALUE_KIND | proc_ops::OP_IS_EXTERNAL | proc_ops::OP_TIME_ZONE | proc_ops::OP_ENV_NAMES_EQUAL
        | proc_ops::OP_IDLE_TIME_NS | proc_ops::OP_LOOP_START_MS
        | proc_ops::OP_CALL_SITES | proc_ops::OP_ASYNC_CONTEXT
        | proc_ops::OP_HEAP_STATS | proc_ops::OP_VIEW_NAMES | proc_ops::OP_RSS => {
            proc_ops::dispatch_proc(vm, args, op)
        }
        #[cfg(unix)]
        proc_ops::OP_GETUID..=proc_ops::OP_GETGROUPS | proc_ops::OP_UMASK | proc_ops::OP_KILL => {
            proc_ops::dispatch_proc(vm, args, op)
        }
        10..=21 | 25..=28 | 40..=44 | 47 | 108..=116
        | fs_ops::CHOWN..=fs_ops::FCHOWN
        | fs_ops::UTIMES..=fs_ops::STATFS => fs_ops::dispatch_fs(vm, args, op),
        #[cfg(feature = "zlib")]
        50..=59 => zlib_ops::dispatch_zlib(vm, args, op),
        #[cfg(feature = "crypto")]
        60..=69 | crypto_ops::CERTIFICATE | crypto_ops::RANDOM_INT..=crypto_ops::AGREE | crypto_ops::SCRYPT
        | crypto_ops::CIPHER_OPEN..=crypto_ops::VERIFY => crypto_ops::dispatch_crypto(vm, args, op),
        #[cfg(feature = "sqlite")]
        70..=79 => sqlite_ops::dispatch_sqlite(vm, args, op),
        #[cfg(feature = "net")]
        80..=81 | net_ops::OP_FETCH_UPLOAD => net_ops::dispatch_net(vm, args, op),
        #[cfg(all(feature = "net", unix))]
        dns_ops::LOOKUP | dns_ops::QUERY_ID => dns_ops::dispatch(vm, args, op),
        #[cfg(feature = "net")]
        tcp_ops::LISTEN..=tcp_ops::OPTIONS | tcp_ops::TLS_PAIR | tcp_ops::TLS_CONTEXT | tcp_ops::TLS_PEER => tcp_ops::dispatch(vm, args, op),
        #[cfg(feature = "net")]
        dgram_ops::OP => dgram_ops::dispatch(vm, args),
        #[cfg(all(feature = "net", unix))]
        tcp_ops::ADOPT => tcp_ops::dispatch(vm, args, op),
        #[cfg(feature = "net")]
        http_client_ops::PARSE_HEAD => http_client_ops::parse_head(vm, args),
        #[cfg(feature = "net")]
        http2_ops::CONNECT..=http2_ops::SET_REF | http2_ops::RESPOND => http2_ops::dispatch(vm, args, op),
        #[cfg(feature = "net")]
        90..=99 | http_server_ops::OP_HTTP_SRV_CLOSE_CONNECTION | http_server_ops::OP_HTTPS_CHECK
        | http_server_ops::OP_HTTP_SRV_READ | http_server_ops::OP_HTTP_SRV_CONNECTIONS
        | http_server_ops::OP_HTTP_SRV_SOCKET_OPTIONS | http_server_ops::OP_HTTP_SRV_REPLAY
        | http_server_ops::OP_HTTP_SRV_BYTES_READ
        | http_server_ops::OP_HTTP_SRV_UPGRADE => {
            http_server_ops::dispatch_http_server(vm, args, op)
        }
        _ if crate::capabilities::restricted() => {
            Err(crate::capabilities::denied(vm, "host.unknown", ""))
        }
        _ => Ok(Value::UNDEFINED),
    }
}
