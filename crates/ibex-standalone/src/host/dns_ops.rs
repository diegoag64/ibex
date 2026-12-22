//! @ref LLP 0019.003#51-duplex-tcp — system resolver calls share the network loop.
//! Only owned inputs, results and the opaque promise handle cross threads.
use super::{EVENT_LOOP, event_loop::HostEvent, net_ops::net_runtime_spawn};
use ibex_value::Value;
use ibex_vm::{HostPromise, Vm, VmError};
use std::ffi::{CStr, CString};
use std::net::SocketAddr;
use std::ptr;

pub(super) const LOOKUP: u16 = 120;
pub(super) const QUERY_ID: u16 = 152;
const NOT_FOUND: i32 = -3008;
const FAILED: i32 = -3004;

// @ref LLP 0019.003#51-duplex-tcp — use the network profile's RNG
// even if the application has no access to the crypto module.
fn query_id(vm: &mut Vm) -> Result<Value, Value> {
    let mut bytes = [0; 2];
    #[allow(deprecated)]
    static RANDOM: std::sync::LazyLock<&'static dyn rustls::crypto::SecureRandom> =
        std::sync::LazyLock::new(|| rustls::crypto::ring::default_provider().secure_random);
    RANDOM
        .fill(&mut bytes)
        .map_err(|_| super::throw_io(vm, "Cannot generate DNS query ID"))?;
    Ok(Value::from_f64(u16::from_ne_bytes(bytes) as f64))
}

pub struct Completion {
    promise: HostPromise,
    result: Result<Vec<String>, i32>,
}

pub(super) fn install(vm: &mut Vm, root: usize, ops: &mut Vec<(&str, u16)>) -> Result<(), VmError> {
    ops.extend([("dnsLookup", LOOKUP), ("dnsQueryId", QUERY_ID)]);
    for (name, flags) in [
        ("ADDRCONFIG", libc::AI_ADDRCONFIG),
        ("ALL", libc::AI_ALL),
        ("V4MAPPED", libc::AI_V4MAPPED),
    ] {
        super::set_prop(vm, root, name, Value::from_f64(flags as f64))
            .map_err(|_| VmError::OutOfMemory)?;
    }
    Ok(())
}

pub(super) fn dispatch(vm: &mut Vm, args: &[Value], op: u16) -> Result<Value, Value> {
    if op == QUERY_ID {
        return query_id(vm);
    }
    let name =
        ibex_vm::coerce::to_string_val(vm, args.first().copied().unwrap_or(Value::UNDEFINED))?;
    let number = |i: usize| args.get(i).and_then(|v| v.as_f64()).unwrap_or(0.0) as i32;
    let (family, flags, port) = (number(1), number(2), number(3));
    let (value, promise) = vm
        .create_host_promise(0)
        .map_err(|_| vm.make_type_error("Cannot allocate DNS promise"))?;
    let sender = EVENT_LOOP.with(|el| {
        let mut el = el.borrow_mut();
        el.inc_net();
        el.sender()
    });
    net_runtime_spawn(async move {
        let result = tokio::task::spawn_blocking(move || {
            if port < 0 {
                lookup(&name, family, flags)
            } else {
                lookup_service(&name, port as u16)
            }
        })
        .await
        .unwrap_or(Err(FAILED));
        let _ = sender.send(HostEvent::Dns(Completion { promise, result }));
    });
    Ok(value)
}

pub(super) fn deliver(vm: &mut Vm, event: Completion) -> Result<(), VmError> {
    EVENT_LOOP.with(|el| el.borrow_mut().dec_net());
    match event.result {
        Ok(items) => {
            let result = super::alloc_str_array(vm, &items).map_err(|_| VmError::OutOfMemory)?;
            vm.resolve_host_promise(&event.promise, result)
        }
        Err(errno) => vm.reject_host_promise(&event.promise, Value::from_f64(errno as f64)),
    }
}

// Translate the native EAI values into the stable numbers exposed by Node.
fn errno(status: i32) -> i32 {
    match status {
        libc::EAI_AGAIN => -3001,
        libc::EAI_BADFLAGS => -3002,
        libc::EAI_FAIL => FAILED,
        libc::EAI_FAMILY => -3005,
        libc::EAI_MEMORY => -3006,
        _ => NOT_FOUND,
    }
}

fn lookup(host: &str, family: i32, flags: i32) -> Result<Vec<String>, i32> {
    // Node's resolver rejects a name over 255 bytes before calling the OS.
    if host.len() > 255 {
        return Err(-libc::EINVAL);
    }
    let name = CString::new(host).map_err(|_| NOT_FOUND)?;
    // SAFETY: zero flags, lengths and null pointers form valid empty hints.
    let mut hints: libc::addrinfo = unsafe { std::mem::zeroed() };
    hints.ai_family = match family {
        4 => libc::AF_INET,
        6 => libc::AF_INET6,
        _ => libc::AF_UNSPEC,
    };
    hints.ai_socktype = libc::SOCK_STREAM;
    hints.ai_flags = flags & (libc::AI_ADDRCONFIG | libc::AI_ALL | libc::AI_V4MAPPED);
    let mut head = ptr::null_mut();
    // SAFETY: name is NUL-terminated, hints and the out pointer live through the call.
    let status = unsafe { libc::getaddrinfo(name.as_ptr(), ptr::null(), &hints, &mut head) };
    if status != 0 {
        return Err(errno(status));
    }
    if head.is_null() {
        return Err(NOT_FOUND);
    }
    let mut cursor = head;
    let mut results = Vec::new();
    // SAFETY: getaddrinfo owns this linked list and each address until freeaddrinfo.
    // Read addresses in system order. Copy the bytes before freeing the list.
    unsafe {
        while let Some(info) = cursor.as_ref() {
            cursor = info.ai_next;
            let ip = match info.ai_family {
                libc::AF_INET => {
                    let addr = &*info.ai_addr.cast::<libc::sockaddr_in>();
                    std::net::Ipv4Addr::from(addr.sin_addr.s_addr.to_ne_bytes()).to_string()
                }
                libc::AF_INET6 => {
                    let addr = &*info.ai_addr.cast::<libc::sockaddr_in6>();
                    std::net::Ipv6Addr::from(addr.sin6_addr.s6_addr).to_string()
                }
                _ => continue,
            };
            if !results.contains(&ip) {
                results.push(ip);
            }
        }
        libc::freeaddrinfo(head);
    }
    if results.is_empty() {
        Err(NOT_FOUND)
    } else {
        Ok(results)
    }
}

fn lookup_service(address: &str, port: u16) -> Result<Vec<String>, i32> {
    let ip = address.parse().map_err(|_| NOT_FOUND)?;
    let addr = socket2::SockAddr::from(SocketAddr::new(ip, port));
    let mut host = [0; 1025];
    let mut service = [0; 64];
    // SAFETY: SockAddr supplies a matching pointer and length. Both output
    // buffers have the stated capacities and are NUL-terminated on success.
    unsafe {
        let status = libc::getnameinfo(
            addr.as_ptr().cast(),
            addr.len(),
            host.as_mut_ptr(),
            host.len() as _,
            service.as_mut_ptr(),
            service.len() as _,
            libc::NI_NAMEREQD,
        );
        if status != 0 {
            return Err(errno(status));
        }
        Ok(vec![
            CStr::from_ptr(host.as_ptr()).to_string_lossy().into_owned(),
            CStr::from_ptr(service.as_ptr())
                .to_string_lossy()
                .into_owned(),
        ])
    }
}
