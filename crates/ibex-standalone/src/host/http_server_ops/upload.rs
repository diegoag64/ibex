//! @ref LLP 0019.003#5-http-server — pull Node request frames on Readable
//! demand. The Web listener still validates the entire body before dispatch.
use super::*;
use std::sync::mpsc::Sender;

pub(super) struct Reader {
    demand: tokio_mpsc::Sender<()>,
    // Removing the pending request also cancels a blocked socket read.
    _lifetime: oneshot::Sender<()>,
    pub handoff: Option<oneshot::Sender<Upgrade>>,
}

pub(super) struct Source {
    capture: Option<Arc<Mutex<pipeline::TrailerCapture>>>,
    demand: tokio_mpsc::Receiver<()>,
    cancel: oneshot::Receiver<()>,
}

pub(super) fn channel(capture: Option<Arc<Mutex<pipeline::TrailerCapture>>>) -> (Reader, Source) {
    let (demand, rx) = tokio_mpsc::channel(1);
    let (stop, cancel) = oneshot::channel();
    (
        Reader {
            demand,
            _lifetime: stop,
            handoff: None,
        },
        Source {
            demand: rx,
            cancel,
            capture,
        },
    )
}

impl Reader {
    pub fn pull(&self) {
        let _ = self.demand.try_send(());
    }
}

pub enum Part {
    Data(Bytes, OwnedSemaphorePermit),
    End(Vec<(String, String)>),
}

pub(super) fn rejected(status: StatusCode) -> hyper::Response<HyperRespBody> {
    simple_response(
        status,
        match status {
            StatusCode::PAYLOAD_TOO_LARGE => "Payload Too Large",
            StatusCode::REQUEST_TIMEOUT => "Request Timeout",
            StatusCode::SERVICE_UNAVAILABLE => "Server Busy",
            _ => "Bad Request",
        },
    )
}

async fn reserve(cfg: &ServerConfig, units: usize) -> Result<OwnedSemaphorePermit, StatusCode> {
    cfg.body_budget
        .clone()
        .acquire_many_owned(units as u32)
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)
}

async fn timed<T>(
    cfg: &ServerConfig,
    read: impl Future<Output = Result<T, StatusCode>>,
) -> Result<T, StatusCode> {
    match cfg.idle_timeout {
        Some(dur) => tokio::time::timeout(dur, read)
            .await
            .map_err(|_| StatusCode::REQUEST_TIMEOUT)?,
        None => read.await,
    }
}

pub(super) async fn collect(
    cfg: &ServerConfig,
    incoming: &mut Incoming,
) -> Result<(Option<Vec<u8>>, Vec<OwnedSemaphorePermit>), StatusCode> {
    timed(cfg, async {
        let mut bytes = Vec::new();
        let mut permits = Vec::new();
        let mut charged = 0;
        while let Some(frame) = incoming.frame().await {
            let frame = frame.map_err(|_| StatusCode::BAD_REQUEST)?;
            if let Ok(data) = frame.into_data() {
                let len = bytes.len().saturating_add(data.len());
                if len > cfg.max_buffered_body_bytes {
                    return Err(StatusCode::PAYLOAD_TOO_LARGE);
                }
                let units = len.div_ceil(BODY_BUDGET_UNIT);
                if units > charged {
                    permits.push(reserve(cfg, units - charged).await?);
                    charged = units;
                }
                bytes.extend_from_slice(&data);
            }
        }
        Ok(((!bytes.is_empty()).then_some(bytes), permits))
    })
    .await
}

// @ref LLP 0019.003#5-http-server — distinguish a complete upload
// followed by a half-close from a body still waiting for more bytes.
async fn next_frame(
    body: &mut Incoming,
    conn: &HttpConnection,
    id: u64,
    chunked: bool,
) -> Result<Option<hyper::body::Frame<Bytes>>, StatusCode> {
    use futures_util::FutureExt;
    // Hyper can be reading the next head while the previous body
    // channel remains open. Trust its decoded Content-Length.
    if hyper::body::Body::is_end_stream(body) {
        return Ok(None);
    }
    let next = body.frame();
    tokio::pin!(next);
    let frame = tokio::select! {
        biased;
        frame = &mut next => frame,
        _ = conn.upload_eof(id) => {
            // Catch a frame queued between the two polls.
            if let Some(last) = next.as_mut().now_or_never() {
                last
            } else if chunked && conn.release_reader(id) {
                // Hyper 1.13 can retain validated trailers behind the
                // sender's shutdown error after an early response.
                // Require a real trailer frame from Hyper in that case.
                let last = match next.await {
                    Some(Err(e)) if e.is_incomplete_message() => body.frame().now_or_never().flatten(),
                    other => other,
                };
                let trailers = last.and_then(Result::ok).filter(|f| f.is_trailers());
                return trailers.map(Some).ok_or(StatusCode::BAD_REQUEST);
            } else {
                return Err(StatusCode::BAD_REQUEST);
            }
        },
    };
    frame.transpose().map_err(|_| StatusCode::BAD_REQUEST)
}

impl Source {
    async fn pump(
        mut self,
        active: Arc<InFlight>,
        mut body: Incoming,
        id: u64,
        tx: Sender<HostEvent>,
        conn: Arc<HttpConnection>,
    ) -> Result<(), StatusCode> {
        let send = |part| {
            tx.send(HostEvent::HttpServer(HttpServerEvent::Upload { id, part }))
                .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)
        };
        let cfg = &active.config;
        let read = async {
            while self.demand.recv().await.is_some() {
                let frame = next_frame(&mut body, &conn, id, self.capture.is_some()).await?;
                let Some(frame) = frame else {
                    return send(Part::End(Vec::new()));
                };
                match frame.into_data() {
                    Ok(data) => {
                        let permit = reserve(cfg, data.len().div_ceil(BODY_BUDGET_UNIT)).await?;
                        send(Part::Data(data, permit))?;
                    }
                    Err(frame) => {
                        let trailers =
                            frame.into_trailers().map_err(|_| StatusCode::BAD_REQUEST)?;
                        let fields = self
                            .capture
                            .as_ref()
                            .and_then(|c| c.lock().unwrap().fields(&trailers));
                        let pairs = match fields {
                            Some(fields) => fields.0,
                            None => trailers
                                .iter()
                                .map(|(k, v)| {
                                    (
                                        k.to_string(),
                                        v.as_bytes().iter().copied().map(char::from).collect(),
                                    )
                                })
                                .collect(),
                        };
                        return send(Part::End(pairs));
                    }
                }
            }
            Ok(())
        };
        tokio::select! {
            biased;
            _ = &mut self.cancel => (),
            result = read => result?,
        }
        // A completed response may have released the other reference.
        // Publish the end before dropping the last exchange guard.
        conn.received(id, &tx);
        drop(active);
        Ok(())
    }

    pub(super) async fn respond(
        self,
        active: Arc<InFlight>,
        incoming: Incoming,
        id: u64,
        tx: Sender<HostEvent>,
        mut response: oneshot::Receiver<OutboundResponse>,
        conn: Arc<HttpConnection>,
    ) -> Result<Result<OutboundResponse, oneshot::error::RecvError>, StatusCode> {
        let chunked = self.capture.is_some();
        let mut pump = Box::pin(self.pump(active, incoming, id, tx.clone(), conn.clone()));
        tokio::select! {
            biased;
            result = &mut pump => {
                result?;
                Ok(response.await)
            }
            head = &mut response => {
                // A handler can pipe the request straight to the response.
                // After sending headers, a read failure must close
                // this connection. No second response can be sent.
                if head.is_ok() {
                    conn.committed(id);
                    tokio::spawn(async move {
                        if pump.await.is_err() {
                            let _ = tx.send(HostEvent::HttpServer(HttpServerEvent::ClientClosed { req_id: id }));
                            conn.close.notify_one();
                        }
                    });
                    // Let Hyper deliver any buffered final frame while
                    // still writing this response. Never wait for the peer.
                    if chunked {
                        tokio::task::yield_now().await;
                    }
                }
                Ok(head)
            }
        }
    }
}

impl PendingReqChannels {
    pub(super) fn handoff(&mut self, conn: &HttpConnection, sender: oneshot::Sender<Upgrade>) {
        if let Some(guard) = &self.guard {
            guard.client_closed_sent.store(true, Ordering::Release);
        }
        *conn.upgrade.lock().unwrap() = Some(sender);
        conn.close.notify_one();
    }
}

pub(super) fn deliver(vm: &mut Vm, root: usize, id: u64, part: Part) -> Result<(), VmError> {
    let mut scope = vm.root_scope();
    let arg = match part {
        Part::Data(bytes, _permit) => crate::host::alloc_u8_array(scope.vm(), bytes.to_vec())
            .map_err(|_| VmError::OutOfMemory)?,
        Part::End(trailers) => {
            let pairs = alloc_array(scope.vm(), trailers.len() * 2, ElementsKind::PackedValues)
                .map_err(|_| VmError::OutOfMemory)?;
            let key = scope.root(Value::from_object(pairs));
            for (name, value) in &trailers {
                for field in [name, value] {
                    let s = scope
                        .vm()
                        .alloc_str(field)
                        .map_err(|_| VmError::OutOfMemory)?;
                    let p = scope.get_ptr(key);
                    array_push(scope.vm(), p, Value::from_string(s))
                        .map_err(|_| VmError::OutOfMemory)?;
                }
            }
            // Do not give the raw socket to TCP until Hyper has consumed all
            // framing, including trailers. A failed upload drops the sender.
            let pending = shared_pending_map();
            let mut map = pending.lock().unwrap();
            if let Some(p) = map.get_mut(&id) {
                if let Some(sender) = p.upload.take().and_then(|u| u.handoff)
                    && let Some(conn) = p.upgrade.take()
                {
                    p.handoff(&conn, sender);
                } else if p.head_tx.is_none() && p.stream_tx.is_none() {
                    map.remove(&id);
                }
            }
            scope.get(key)
        }
    };
    let key = scope.root(arg);
    let obj = scope.vm_ref().root_at(root);
    let atom = scope.vm().roots.atoms.intern("onHttpUpload");
    let callback = get_prop_by_atom(scope.vm(), obj, atom);
    let args = [Value::from_f64(id as f64), scope.get(key)];
    scope
        .vm()
        .call_value(callback, Value::UNDEFINED, &args)
        .map_err(|exc| VmError::Thrown(scope.vm().format_value(exc)))?;
    Ok(())
}
