//! @ref LLP 0019.003#5-http-server — an HTTP server may receive an
//! already accepted socket from another process without binding a port.
use super::*;

pub(super) enum Source {
    Listener(BoundListener),
    #[cfg(unix)]
    Socket(socket2::Socket, Vec<u8>),
}

#[derive(Clone)]
pub(super) struct Budgets {
    pub slots: Arc<Semaphore>,
    pub body: Arc<Semaphore>,
    pub dispatch: Arc<Semaphore>,
}

impl Budgets {
    fn new(capacity: usize) -> Self {
        Self {
            slots: Arc::new(Semaphore::new(capacity)),
            body: Arc::new(Semaphore::new(MAX_GLOBAL_BODY_PERMITS)),
            dispatch: Arc::new(Semaphore::new(MAX_PENDING_DISPATCH)),
        }
    }
}

pub(super) struct Binding {
    pub source: Source,
    pub addr: Option<SocketAddr>,
    pub guard: Option<Box<SocketGuard>>,
}

pub(super) fn bind(
    vm: &mut Vm,
    args: &[Value],
    node: bool,
    hostname: &str,
    port: u16,
) -> Result<Binding, Value> {
    let number = |i| args.get(i).and_then(|v: &Value| v.as_f64()).unwrap_or(0.);
    let cluster = number(21) as i64;
    let socket = number(22) as u64;
    let path = args.get(11).filter(|v| v.is_string());
    let fd = args.get(30).and_then(|v| v.as_f64());
    super::super::permissions::endpoint(
        vm,
        hostname,
        port,
        true,
        cluster != 0 || socket != 0 || path.is_some() || fd.is_some(),
    )?;
    // @ref LLP 0019.003#45-worker-threads — a source worker uses embedded
    // process settings but can serve an existing socket from its own TCP table.
    #[cfg(feature = "workers")]
    let worker_socket = socket != 0
        && cluster == 0
        && path.is_none()
        && fd.is_none()
        && super::super::workers::is_worker();
    #[cfg(not(feature = "workers"))]
    let worker_socket = false;
    let embedded = !worker_socket && super::super::EMBEDDED_CONFIG.with_borrow(Option::is_some);
    if (cluster != 0 || socket != 0 || path.is_some() || fd.is_some()) && (!node || embedded)
    {
        return Err(throw_io(
            vm,
            "Local sockets require standalone Node networking",
        ));
    }
    #[cfg(not(unix))]
    if cluster != 0 || socket != 0 || fd.is_some() {
        return Err(throw_io(vm, "Socket transfer requires Unix IPC"));
    }
    #[cfg(unix)]
    if socket != 0 {
        let bytes = match args.get(23) {
            Some(v) if v.is_object() => extract_bytes(vm, *v)?,
            _ => Vec::new(),
        };
        let fd = EVENT_LOOP
            .with_borrow(|el| el.tcp.duplicate(socket))
            .map_err(|e| tcp_ops::error_value(vm, "accept", &e))?;
        let socket = socket2::Socket::from(fd);
        socket
            .peer_addr()
            .map_err(|e| tcp_ops::error_value(vm, "getpeername", &e))?;
        // Derive the HTTP Host policy from the kernel's local endpoint.
        let endpoint = socket
            .local_addr()
            .map_err(|e| tcp_ops::error_value(vm, "getsockname", &e))?;
        return Ok(Binding {
            source: Source::Socket(socket, bytes),
            addr: endpoint.as_socket(),
            guard: None,
        });
    }
    #[cfg(unix)]
    if cluster != 0 {
        let addr = if path.is_some() {
            None
        } else {
            let ip = hostname
                .parse()
                .map_err(|_| throw_io(vm, "Invalid cluster address"))?;
            Some(SocketAddr::new(ip, port))
        };
        let listener = tcp_ops::cluster_listener(cluster)
            .map_err(|e| tcp_ops::error_value(vm, "listen", &e))?;
        return Ok(Binding {
            source: Source::Listener(listener),
            addr,
            guard: None,
        });
    }
    let backlog = args.get(12).and_then(|v| v.as_f64()).unwrap_or(511.) as i32;
    #[cfg(unix)]
    if let Some(fd) = fd {
        // @ref LLP 0019.003#5-http-server — base the Host policy on the
        // inherited listener's real endpoint, even if options include a host.
        let (listener, addr, guard) = tcp_ops::inherited_listener(fd as i32, backlog)
            .map_err(|e| tcp_ops::error_value(vm, "listen", &e))?;
        return Ok(Binding {
            source: Source::Listener(listener),
            addr,
            guard: Some(guard),
        });
    }
    if let Some(v) = path {
        let path = to_string_val(vm, *v)?;
        let (listener, guard) = tcp_ops::bind_path(&path, backlog, number(13) as u32)
            .map_err(|e| tcp_ops::error_value(vm, "listen", &e))?;
        return Ok(Binding {
            source: Source::Listener(listener),
            addr: None,
            guard: Some(guard),
        });
    }
    let host = if hostname.eq_ignore_ascii_case("localhost") {
        "127.0.0.1"
    } else {
        hostname
    };
    let addr = if let Ok(ip) = host.parse::<IpAddr>() {
        SocketAddr::new(ip, port)
    } else {
        (host, port)
            .to_socket_addrs()
            .map_err(|e| throw_errno(vm, &e, "listen", Some(hostname)))?
            .next()
            .ok_or_else(|| {
                throw_io(
                    vm,
                    &format!("Ibex.serve: failed to resolve hostname {hostname:?}"),
                )
            })?
    };
    let listener = if node {
        let flag = |i| args.get(i).and_then(|v: &Value| v.as_bool()) == Some(true);
        tcp_ops::bind_tcp(addr, backlog, flag(28), flag(29))
            .map_err(|e| tcp_ops::error_value(vm, "listen", &e))?
    } else {
        let listener = StdTcpListener::bind(addr)
            .map_err(|e| throw_errno(vm, &e, "listen", Some(&format!("{hostname}:{port}"))))?;
        listener
            .set_nonblocking(true)
            .map_err(|e| throw_errno(vm, &e, "listen", None))?;
        listener
    };
    let bound = listener
        .local_addr()
        .map_err(|e| throw_errno(vm, &e, "listen", None))?;
    Ok(Binding {
        source: Source::Listener(BoundListener::Tcp(listener)),
        addr: Some(bound),
        guard: None,
    })
}

impl Source {
    // An explicit connection event has no listener to supply limits.
    // Share the default limits across handoffs on this VM thread so a
    // burst cannot acquire a fresh 32 MiB body budget for every socket.
    pub(super) fn budgets(&self, capacity: usize) -> Budgets {
        match self {
            Self::Listener(_) => Budgets::new(capacity),
            #[cfg(unix)]
            Self::Socket(..) => {
                thread_local! { static HANDOFF: Budgets = Budgets::new(64); }
                HANDOFF.with(Clone::clone)
            }
        }
    }

    pub(super) async fn run(
        self,
        cfg: Arc<ServerConfig>,
        shutdown: oneshot::Receiver<bool>,
        tx: std::sync::mpsc::Sender<HostEvent>,
        pending: Arc<Mutex<HashMap<u64, PendingReqChannels>>>,
    ) {
        match self {
            Self::Listener(listener) => run_server_loop(listener, cfg, shutdown, tx, pending).await,
            #[cfg(unix)]
            Self::Socket(socket, bytes) => {
                let server_id = cfg.server_id;
                if let Ok(stream) = tcp_ops::Transport::adopt(socket)
                    && let Ok(permit) = cfg.slots.clone().try_acquire_owned()
                {
                    let (_guard, closing) = tokio::sync::watch::channel(false);
                    let driver = connection::Listener {
                        cfg,
                        tx: tx.clone(),
                        pending,
                        closing,
                    };
                    driver
                        .serve(
                            stream,
                            permit,
                            async {
                                let _ = shutdown.await;
                            },
                            bytes,
                        )
                        .await;
                }
                let _ = tx.send(HostEvent::HttpServer(HttpServerEvent::Stopped {
                    server_id,
                }));
            }
        }
    }
}

#[cfg(all(test, unix))]
#[test]
fn handed_off_sockets_share_admission_and_body_limits() {
    let (a, b) = std::os::unix::net::UnixStream::pair().unwrap();
    let one = Source::Socket(a.into(), Vec::new()).budgets(64);
    let two = Source::Socket(b.into(), Vec::new()).budgets(64);
    let _slots = one.slots.try_acquire_many(64).unwrap();
    let _body = one
        .body
        .try_acquire_many(MAX_GLOBAL_BODY_PERMITS as u32)
        .unwrap();
    assert!(two.slots.try_acquire().is_err());
    assert!(two.body.try_acquire().is_err());
    assert!(Arc::ptr_eq(&one.dispatch, &two.dispatch));
}
