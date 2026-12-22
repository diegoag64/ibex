//! @ref LLP 0019.003#51-duplex-tcp — one VM delivery per UDP datagram.
//! The VM owns socket options. The network task owns readiness and the
//! ordered send queue. A close drains submitted sends before releasing the port.

use super::event_loop::HostEvent;
use super::net_ops::net_runtime_spawn;
use super::tcp_ops::{addresses, error_value};
use super::{CliHostHandle, EVENT_LOOP, alloc_str_val, alloc_u8_array, extract_bytes, set_prop};
use ibex_value::Value;
use ibex_vm::{Vm, VmError, coerce::to_string_val};
use socket2::{Domain, Socket, Type};
use std::collections::HashMap;
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use tokio::net::UdpSocket;
use tokio::sync::mpsc;

pub(super) const OP: u16 = 151;

pub struct Event(u64, Notice);
enum Notice {
    Packet(Vec<u8>, SocketAddr),
    Sent(io::Result<usize>),
    Error(io::Error),
    Closed,
}
enum Command {
    Receive,
    Send(Vec<u8>, SocketAddr),
    Close,
}

struct Handle {
    socket: Socket,
    peer_change: Arc<Mutex<()>>,
    tx: mpsc::UnboundedSender<Command>,
    refed: bool,
    closing: bool,
    writes: usize,
}

#[derive(Default)]
pub(super) struct Handles {
    next: u64,
    entries: HashMap<u64, Handle>,
}

impl Handles {
    #[cfg(unix)]
    pub(super) fn duplicate(&self, id: u64) -> io::Result<std::os::fd::OwnedFd> {
        let h = self
            .entries
            .get(&id)
            .filter(|h| !h.closing)
            .ok_or(io::ErrorKind::NotConnected)?;
        Ok(h.socket.try_clone()?.into())
    }

    pub(super) fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub(super) fn is_active(&self) -> bool {
        self.entries
            .values()
            .any(|h| h.refed || h.closing || h.writes != 0)
    }

    pub(super) fn clear(&mut self) {
        self.entries.clear();
    }
}

async fn run(
    socket: Socket,
    peer_change: Arc<Mutex<()>>,
    mut receive: bool,
    mut commands: mpsc::UnboundedReceiver<Command>,
    post: &impl Fn(Notice) -> bool,
) -> io::Result<()> {
    let udp = UdpSocket::from_std(socket.into())?;
    loop {
        tokio::select! {
            command = commands.recv() => match command {
                None | Some(Command::Close) => return Ok(()),
                Some(Command::Receive) => receive = true,
                Some(Command::Send(bytes, dest)) => {
                    // A connected Darwin socket rejects sendto even for
                    // its own peer. Keep the peer check and nonblocking
                    // send together, never hold the lock across an await.
                    let sent = loop {
                        udp.writable().await?;
                        let _guard = peer_change.lock().unwrap();
                        let result = if udp.peer_addr().ok() == Some(dest) {
                            udp.try_send(&bytes)
                        } else {
                            udp.try_send_to(&bytes, dest)
                        };
                        match result {
                            Err(e) if e.kind() == io::ErrorKind::WouldBlock => continue,
                            done => break done,
                        }
                    };
                    if !post(Notice::Sent(sent)) { return Ok(()); }
                }
            },
            ready = udp.readable(), if receive => {
                ready?;
                // Allocate only after readiness. Even a zero-byte packet
                // has a sender and must never be interpreted as EOF.
                let mut buf = vec![0; 65536];
                let notice = match udp.try_recv_from(&mut buf) {
                    Ok((size, addr)) => {
                        buf.truncate(size);
                        buf.shrink_to_fit();
                        Notice::Packet(buf, addr)
                    }
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => continue,
                    Err(e) => Notice::Error(e),
                };
                if !post(notice) { return Ok(()); }
                receive = false;
            }
        }
    }
}

fn register(socket: Socket, refed: bool, receive: bool) -> io::Result<u64> {
    let io = socket.try_clone()?;
    let peer_change = Arc::new(Mutex::new(()));
    let (tx, rx) = mpsc::unbounded_channel();
    let (id, events) = EVENT_LOOP.with_borrow_mut(|el| {
        el.udp.next += 1;
        let id = el.udp.next;
        el.udp.entries.insert(
            id,
            Handle {
                socket,
                peer_change: peer_change.clone(),
                tx,
                refed,
                closing: false,
                writes: 0,
            },
        );
        (id, el.sender())
    });
    net_runtime_spawn(async move {
        let post = |notice| events.send(HostEvent::Datagram(Event(id, notice))).is_ok();
        if let Err(err) = run(io, peer_change, receive, rx, &post).await {
            post(Notice::Error(err));
        }
        post(Notice::Closed);
    });
    Ok(id)
}

// @ref LLP 0019.003#44-child-processes — only import an IP datagram
// socket of the declared family. Dropping the OwnedFd handles rejection.
#[cfg(unix)]
pub(super) fn import(fd: std::os::fd::OwnedFd, family: u8) -> io::Result<u64> {
    let socket = Socket::from(fd);
    let local = socket.local_addr()?;
    let matches_family = match family {
        4 => local.is_ipv4(),
        6 => local.is_ipv6(),
        _ => false,
    };
    if socket.r#type()? != Type::DGRAM || !matches_family {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    socket.set_nonblocking(true)?;
    register(socket, true, true)
}

fn bind(addr: SocketAddr, reuse: bool, reuse_port: bool, only_v6: bool) -> io::Result<Socket> {
    let socket = Socket::new(Domain::for_address(addr), Type::DGRAM, None)?;
    socket.set_nonblocking(true)?;
    if addr.is_ipv6() {
        socket.set_only_v6(only_v6)?;
    }
    if reuse {
        socket.set_reuse_address(true)?;
    }
    // Darwin uses SO_REUSEPORT for duplicate UDP binds, but does not
    // offer the load distribution Node requires for explicit reusePort.
    if reuse_port && cfg!(target_vendor = "apple") {
        return Err(io::ErrorKind::Unsupported.into());
    }
    if reuse_port || (reuse && cfg!(target_vendor = "apple")) {
        #[cfg(all(
            unix,
            not(any(target_os = "solaris", target_os = "illumos", target_os = "cygwin"))
        ))]
        socket.set_reuse_port(true)?;
        #[cfg(not(all(
            unix,
            not(any(target_os = "solaris", target_os = "illumos", target_os = "cygwin"))
        )))]
        return Err(io::ErrorKind::Unsupported.into());
    }
    socket.bind(&addr.into())?;
    Ok(socket)
}

#[cfg(unix)]
fn disconnect(socket: &Socket) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    // SAFETY: a zeroed sockaddr has family AF_UNSPEC, the kernel's
    // disconnect request for a datagram socket. The descriptor and the
    // address are live for the entire synchronous call.
    let addr: libc::sockaddr = unsafe { std::mem::zeroed() };
    let rc = unsafe { libc::connect(socket.as_raw_fd(), &addr, size_of_val(&addr) as _) };
    if rc == 0 {
        return Ok(());
    }
    let err = io::Error::last_os_error();
    // Darwin can disconnect and then reject AF_UNSPEC. Confirm the
    // peer is actually gone before accepting either family-specific error.
    #[cfg(target_vendor = "apple")]
    if matches!(err.raw_os_error(), Some(libc::EAFNOSUPPORT | libc::EINVAL))
        && socket
            .peer_addr()
            .is_err_and(|e| e.kind() == io::ErrorKind::NotConnected)
    {
        return Ok(());
    }
    Err(err)
}

#[cfg(not(unix))]
fn disconnect(_: &Socket) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

fn parse<T: std::str::FromStr>(value: &str) -> io::Result<T> {
    value
        .parse()
        .map_err(|_| io::ErrorKind::InvalidInput.into())
}

// Node preserves the zone on link-local addresses. Neither parsing the
// IP alone nor using a numeric scope in the reply preserves an interface name.
fn endpoint(address: &str, port: u16) -> io::Result<SocketAddr> {
    let Some((ip, zone)) = address.split_once('%') else {
        return Ok(SocketAddr::new(parse(address)?, port));
    };
    let index = match zone.parse() {
        Ok(n) => n,
        #[cfg(unix)]
        Err(_) => {
            let name = std::ffi::CString::new(zone).map_err(|_| io::ErrorKind::InvalidInput)?;
            // SAFETY: name is NUL terminated and remains live for this call.
            let n = unsafe { libc::if_nametoindex(name.as_ptr()) };
            if n == 0 {
                return Err(io::ErrorKind::InvalidInput.into());
            }
            n
        }
        #[cfg(not(unix))]
        Err(_) => return Err(io::ErrorKind::Unsupported.into()),
    };
    Ok(std::net::SocketAddrV6::new(parse(ip)?, port, 0, index).into())
}

fn address_info(vm: &mut Vm, id: u64, addr: SocketAddr) -> Result<Value, Value> {
    let info = addresses(vm, id, Some(addr), None)?;
    let SocketAddr::V6(ip) = addr else {
        return Ok(info);
    };
    let index = ip.scope_id();
    if index == 0 {
        return Ok(info);
    }
    let zone = index.to_string();
    #[cfg(unix)]
    let mut zone = zone;
    #[cfg(unix)]
    {
        let mut name = [0; libc::IF_NAMESIZE];
        // SAFETY: if_indextoname writes a terminated name of at most
        // IF_NAMESIZE bytes on success. The array lives through the copy.
        if !unsafe { libc::if_indextoname(index, name.as_mut_ptr()) }.is_null() {
            zone = unsafe { std::ffi::CStr::from_ptr(name.as_ptr()) }
                .to_string_lossy()
                .into_owned();
        }
    }
    let root = vm.push_root(info);
    let result = alloc_str_val(vm, &format!("{}%{zone}", ip.ip()))
        .and_then(|name| set_prop(vm, root, "address", name))
        .map(|_| vm.root_at(root));
    vm.pop_roots(root);
    result
}

fn scope(interface: &str) -> io::Result<u32> {
    match endpoint(interface, 0)? {
        SocketAddr::V6(ip) => Ok(ip.scope_id()),
        _ => Err(io::ErrorKind::InvalidInput.into()),
    }
}

fn option(
    socket: &Socket,
    op: &str,
    n: u32,
    group: &str,
    interface: &str,
    source: &str,
) -> io::Result<usize> {
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    let _ = source;
    let v6 = socket.local_addr()?.is_ipv6();
    match op {
        "getSendBufferSize" => return socket.send_buffer_size(),
        "getRecvBufferSize" => return socket.recv_buffer_size(),
        "setSendBufferSize" => socket.set_send_buffer_size(n as usize)?,
        "setRecvBufferSize" => socket.set_recv_buffer_size(n as usize)?,
        "setBroadcast" => socket.set_broadcast(n != 0)?,
        "setTTL" if v6 => socket.set_unicast_hops_v6(n)?,
        "setTTL" => socket.set_ttl_v4(n)?,
        "setMulticastTTL" if v6 => socket.set_multicast_hops_v6(n)?,
        "setMulticastTTL" => socket.set_multicast_ttl_v4(n)?,
        "setMulticastLoopback" if v6 => socket.set_multicast_loop_v6(n != 0)?,
        "setMulticastLoopback" => socket.set_multicast_loop_v4(n != 0)?,
        "setMulticastInterface" if v6 => socket.set_multicast_if_v6(scope(interface)?)?,
        "setMulticastInterface" => socket.set_multicast_if_v4(&parse(interface)?)?,
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        "addSourceSpecificMembership" | "dropSourceSpecificMembership" => {
            let iface = if interface.is_empty() {
                Ipv4Addr::UNSPECIFIED
            } else {
                parse(interface)?
            };
            if op == "addSourceSpecificMembership" {
                socket.join_ssm_v4(&parse(source)?, &parse(group)?, &iface)?;
            } else {
                socket.leave_ssm_v4(&parse(source)?, &parse(group)?, &iface)?;
            }
        }
        "addMembership" | "dropMembership" => {
            let join = op == "addMembership";
            match parse(group)? {
                IpAddr::V4(ip) => {
                    let iface = if interface.is_empty() {
                        Ipv4Addr::UNSPECIFIED
                    } else {
                        parse(interface)?
                    };
                    if join {
                        socket.join_multicast_v4(&ip, &iface)?;
                    } else {
                        socket.leave_multicast_v4(&ip, &iface)?;
                    }
                }
                IpAddr::V6(ip) => {
                    let iface = if interface.is_empty() {
                        0
                    } else {
                        scope(interface)?
                    };
                    if join {
                        socket.join_multicast_v6(&ip, iface)?;
                    } else {
                        socket.leave_multicast_v6(&ip, iface)?;
                    }
                }
            }
        }
        _ => return Err(io::ErrorKind::Unsupported.into()),
    }
    Ok(0)
}

pub(super) fn dispatch(vm: &mut Vm, args: &[Value]) -> Result<Value, Value> {
    let arg = |i: usize| args.get(i).copied().unwrap_or(Value::UNDEFINED);
    let num = |i| arg(i).as_f64().unwrap_or_default();
    let yes = |i| arg(i).as_bool().unwrap_or_default();
    let op = to_string_val(vm, arg(0))?;
    let id = num(1) as u64;
    let text = |vm: &mut Vm, i| {
        if arg(i).is_string() {
            to_string_val(vm, arg(i))
        } else {
            Ok(String::new())
        }
    };
    let addr = || num(3) as u16;
    let ip = text(vm, 2)?;
    if op == "bind" {
        let socket = endpoint(&ip, addr())
            .and_then(|addr| bind(addr, yes(4), yes(5), yes(6)))
            .map_err(|e| error_value(vm, "bind", &e))?;
        // A cluster coordinator keeps the bound descriptor but never
        // competes with its workers for incoming packets.
        let id = register(socket, yes(7), !yes(8)).map_err(|e| error_value(vm, "bind", &e))?;
        return Ok(Value::from_f64(id as f64));
    }
    if op == "address" || op == "remoteAddress" {
        let address = EVENT_LOOP
            .with_borrow(|el| {
                let h = el.udp.entries.get(&id).ok_or(io::ErrorKind::NotConnected)?;
                if op == "address" {
                    h.socket.local_addr()
                } else {
                    h.socket.peer_addr()
                }
            })
            .map_err(|e| error_value(vm, "getsockname", &e))?;
        return address_info(vm, id, address.as_socket().expect("IP datagram address"));
    }
    let data = (op == "send")
        .then(|| extract_bytes(vm, arg(4)))
        .transpose()?;
    let interface = text(vm, 4)?;
    let group = text(vm, 3)?;
    let source = text(vm, 5)?;
    let value = EVENT_LOOP
        .with_borrow_mut(|el| -> io::Result<usize> {
            let h = el
                .udp
                .entries
                .get_mut(&id)
                .ok_or(io::ErrorKind::NotConnected)?;
            let queue = |command| h.tx.send(command).map_err(|_| io::ErrorKind::BrokenPipe);
            match op.as_str() {
                "ref" => h.refed = yes(2),
                "close" => {
                    h.closing = true;
                    let _ = queue(Command::Close);
                }
                "connect" => {
                    let dest = endpoint(&ip, addr())?;
                    let _guard = h.peer_change.lock().unwrap();
                    h.socket.connect(&dest.into())?;
                }
                "disconnect" => {
                    let _guard = h.peer_change.lock().unwrap();
                    disconnect(&h.socket)?;
                }
                "send" => {
                    let dest = if ip.is_empty() {
                        None
                    } else {
                        Some(endpoint(&ip, addr())?)
                    };
                    // A caller can disconnect or change peers in this
                    // same turn. Try once now and retain the destination
                    // across backpressure. Never retry to a different peer.
                    let bytes = data.unwrap();
                    if h.writes == 0 {
                        let result = match dest {
                            Some(to) => h.socket.send_to(&bytes, &to.into()),
                            None => h.socket.send(&bytes),
                        };
                        match result {
                            Ok(n) => return Ok(n + 1),
                            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                            Err(e) => return Err(e),
                        }
                    }
                    let to = match dest {
                        Some(to) => to,
                        None => h
                            .socket
                            .peer_addr()?
                            .as_socket()
                            .ok_or(io::ErrorKind::NotConnected)?,
                    };
                    queue(Command::Send(bytes, to))?;
                    h.writes += 1;
                }
                _ => return option(&h.socket, &op, num(2) as u32, &group, &interface, &source),
            }
            Ok(0)
        })
        .map_err(|e| error_value(vm, &op, &e))?;
    Ok(Value::from_f64(value as f64))
}

pub(super) fn deliver(host: &CliHostHandle, vm: &mut Vm, event: Event) -> Result<(), VmError> {
    let Event(id, notice) = event;
    let live = EVENT_LOOP.with_borrow_mut(|el| {
        if matches!(notice, Notice::Closed) {
            return el.udp.entries.remove(&id).is_some();
        }
        let Some(h) = el.udp.entries.get_mut(&id) else {
            return false;
        };
        if matches!(notice, Notice::Sent(_)) {
            h.writes -= 1;
            return true;
        }
        !h.closing
    });
    if !live {
        return Ok(());
    }
    let mut scope = vm.root_scope();
    let mut args = [
        Value::from_f64(id as f64),
        Value::UNDEFINED,
        Value::UNDEFINED,
        Value::UNDEFINED,
    ];
    let receive = matches!(notice, Notice::Packet(..) | Notice::Error(_));
    let kind = match notice {
        Notice::Packet(bytes, peer) => {
            let info = address_info(scope.vm(), id, peer).map_err(|_| VmError::OutOfMemory)?;
            let root = scope.root(info);
            args[2] = alloc_u8_array(scope.vm(), bytes).map_err(|_| VmError::OutOfMemory)?;
            args[3] = scope.get(root);
            0
        }
        Notice::Sent(result) => {
            match result {
                Ok(size) => args[3] = Value::from_f64(size as f64),
                Err(err) => args[2] = error_value(scope.vm(), "send", &err),
            }
            1
        }
        Notice::Error(err) => {
            args[2] = error_value(scope.vm(), "recvmsg", &err);
            2
        }
        Notice::Closed => 3,
    };
    args[1] = Value::from_f64(kind as f64);
    let result = host.call_hook(scope.vm(), "onDatagram", &args);
    if receive {
        EVENT_LOOP.with_borrow(|el| {
            if let Some(h) = el.udp.entries.get(&id)
                && !h.closing
            {
                let _ = h.tx.send(Command::Receive);
            }
        });
    }
    result
}
