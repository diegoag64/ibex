//! @ref LLP 0019.003#54-http2-server — multiplex requests on one listener
//! while each JS duplex owns its own read credit, writes and reset.
use super::*;
use crate::host::http_server_ops::{is_allowed_loopback_host, validate_host_header};
use h2::server::{self, SendResponse};
use http::{Response, StatusCode};
use std::{sync::Arc, time::Duration};
use tokio::{
    sync::{OwnedSemaphorePermit, Semaphore},
    task::JoinSet,
};

pub(in crate::host) struct Driver {
    pub connection: u64,
    pub loopback: bool,
    pub tx: Sender<HostEvent>,
    pub dispatch: Arc<Semaphore>,
    pub budget: Arc<Semaphore>,
    pub session_bytes: usize,
}

pub(super) struct Offer {
    pub fields: Vec<String>,
    pub stream: Stream,
    pub assigned: oneshot::Sender<u64>,
    // Even clients immediately resetting every request must wait for VM delivery.
    pub _permit: OwnedSemaphorePermit,
}

pub(super) type Head = (Response<()>, bool);

pub(super) fn response(status: u16, fields: &[String]) -> Result<Response<()>, http::Error> {
    let mut builder = Response::builder().version(Version::HTTP_2).status(status);
    for pair in fields.as_chunks::<2>().0 {
        let bytes: Vec<u8> = pair[1].chars().map(|c| c as u8).collect();
        builder = builder.header(&pair[0], bytes);
    }
    builder.body(())
}

fn authority(req: &Request<h2::RecvStream>, loopback: bool) -> Result<String, StatusCode> {
    if req.method() == http::Method::CONNECT {
        return Err(StatusCode::NOT_IMPLEMENTED);
    }
    let host = req
        .headers()
        .get(http::header::HOST)
        .map(|v| v.to_str())
        .transpose()
        .map_err(|_| StatusCode::BAD_REQUEST)?;
    let name = req
        .uri()
        .authority()
        .map(|a| a.as_str())
        .or(host)
        .ok_or(StatusCode::BAD_REQUEST)?;
    let (hostname, value) = validate_host_header(name).map_err(|_| StatusCode::BAD_REQUEST)?;
    if host.is_some_and(|other| !other.eq_ignore_ascii_case(&value)) {
        return Err(StatusCode::BAD_REQUEST);
    }
    if loopback && !is_allowed_loopback_host(&hostname) {
        return Err(StatusCode::FORBIDDEN);
    }
    Ok(value)
}

impl Driver {
    pub(in crate::host) async fn serve<T: AsyncRead + AsyncWrite + Unpin>(
        self,
        io: T,
        settings: &[u8],
        drain: impl Future<Output = ()>,
    ) -> Result<(), h2::Error> {
        // Charge stream metadata and decoded headers on admission.
        // Native DATA buffering has its own flow-control windows. Never
        // wait on a stream that needs this connection to make progress.
        let admission = Arc::new(Semaphore::new(
            self.session_bytes.min(Semaphore::MAX_PERMITS),
        ));
        let mut builder = server::Builder::new();
        builder
            .max_concurrent_streams(100)
            .max_header_list_size(65535)
            .initial_connection_window_size(self.session_bytes.min(1024 * 1024) as u32);
        for pair in settings.as_chunks::<6>().0 {
            let key = u16::from_be_bytes([pair[0], pair[1]]);
            let n = u32::from_be_bytes([pair[2], pair[3], pair[4], pair[5]]);
            match key {
                1 => builder.header_table_size(n),
                3 => builder.max_concurrent_streams(n),
                4 if n <= 0x7fff_ffff => builder.initial_window_size(n),
                5 if (16384..=16777215).contains(&n) => builder.max_frame_size(n),
                6 => builder.max_header_list_size(n),
                _ => continue,
            };
        }
        tokio::pin!(drain);
        let mut conn = tokio::select! {
            _ = &mut drain => return Ok(()),
            result = tokio::time::timeout(Duration::from_secs(10), builder.handshake(io)) => {
                let Ok(result) = result else { return Ok(()) };
                result?
            }
        };
        let mut tasks = JoinSet::new();
        let mut closing = false;
        loop {
            let (request, mut reply) = tokio::select! {
                _ = &mut drain, if !closing => {
                    closing = true;
                    conn.graceful_shutdown();
                    continue;
                }
                _ = tasks.join_next(), if !tasks.is_empty() => continue,
                item = conn.accept() => match item {
                    None => return Ok(()),
                    Some(result) => result?,
                }
            };
            let name = match authority(&request, self.loopback) {
                Ok(value) => value,
                Err(status) => {
                    let mut response = Response::new(());
                    *response.status_mut() = status;
                    let _ = reply.send_response(response, true);
                    continue;
                }
            };
            // Poll the h2 connection even while a previous request is
            // paused. Refuse excess streams instead of queuing unbounded work.
            let Ok(permit) = self.dispatch.clone().try_acquire_owned() else {
                reply.send_reset(Reason::REFUSED_STREAM);
                continue;
            };
            let (parts, body) = request.into_parts();
            let mut fields = vec![
                self.connection.to_string(),
                body.stream_id().as_u32().to_string(),
                if body.is_end_stream() { "5" } else { "4" }.to_string(),
                ":method".into(),
                parts.method.to_string(),
                ":scheme".into(),
                parts.uri.scheme_str().unwrap_or_default().to_owned(),
                ":authority".into(),
                name,
                ":path".into(),
                parts
                    .uri
                    .path_and_query()
                    .map_or("/", |p| p.as_str())
                    .to_owned(),
            ];
            fields.extend(headers(&parts.headers));
            let charge = 4096 + fields.iter().map(|s| s.len() + 32).sum::<usize>();
            let Ok(reservation) = admission.clone().try_acquire_many_owned(charge as u32) else {
                reply.send_reset(Reason::REFUSED_STREAM);
                continue;
            };
            let (write, writes) = mpsc::channel(1);
            let (read, reads) = mpsc::channel(1);
            let (reset, reset_rx) = oneshot::channel();
            let (head, head_rx) = oneshot::channel();
            let (assigned, id_rx) = oneshot::channel();
            post(
                &self.tx,
                0,
                Notice::Incoming(Box::new(Offer {
                    fields,
                    assigned,
                    _permit: permit,
                    stream: Stream {
                        write,
                        read,
                        reset,
                        head: Some(head),
                    },
                })),
            );
            let tx = self.tx.clone();
            let budget = self.budget.clone();
            tasks.spawn_local(async move {
                let _reservation = reservation;
                let Ok(id) = id_rx.await else { return };
                let io = async {
                    tokio::try_join!(
                        respond(&tx, id, &mut reply, head_rx, writes),
                        receive_body(&tx, id, body, reads, Some(budget))
                    )
                };
                tokio::select! {
                    biased;
                    code = reset_rx => reply.send_reset(Reason::from(code.unwrap_or(8))),
                    result = io => if let Err(e) = result {
                        let event = match e.reason() {
                            Some(code @ (Reason::CANCEL | Reason::NO_ERROR)) => Notice::Aborted(code.into()),
                            _ => Notice::Error(e.into()),
                        };
                        post(&tx, id, event);
                    }
                }
            });
        }
    }
}

async fn respond(
    tx: &Sender<HostEvent>,
    id: u64,
    reply: &mut SendResponse<Bytes>,
    head: oneshot::Receiver<Head>,
    writes: mpsc::Receiver<Option<Bytes>>,
) -> Result<(), h2::Error> {
    let (headers, end) = tokio::select! {
        reset = poll_fn(|cx| reply.poll_reset(cx)) => return Err(reset?.into()),
        result = head => result.map_err(|_|Reason::CANCEL)?,
    };
    let mut send = reply.send_response(headers, end)?;
    upload(tx, id, &mut send, writes, end).await
}
