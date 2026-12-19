use super::{Server, State, http, limits::*};
use crate::cockpit::{accept, projection::OverviewClient};
use hyper::{
    Request, StatusCode,
    body::{Body, Incoming},
    server::conn::http1,
    service::service_fn,
};
use hyper_util::rt::{TokioIo, TokioTimer};
use std::{
    collections::VecDeque,
    future, io,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    pin::Pin,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
    task::{Context, Poll, ready},
};
use tokio::{
    io::{self as tokio_io, AsyncBufRead, AsyncRead, AsyncWrite, BufReader, ReadBuf},
    net::{
        TcpListener, TcpStream,
        tcp::{OwnedReadHalf, OwnedWriteHalf},
    },
    sync::{OwnedSemaphorePermit, Semaphore, watch},
    task::JoinSet,
    time::{self, Instant},
};

pub(crate) struct Listener(TcpListener);

impl Listener {
    pub(crate) async fn bind(port: u16) -> io::Result<Self> {
        Self::bind_at(SocketAddr::from((Ipv4Addr::LOCALHOST, port))).await
    }

    pub(super) async fn bind_at(address: SocketAddr) -> io::Result<Self> {
        loopback(address)?;
        let listener = TcpListener::bind(address).await?;
        loopback(listener.local_addr()?)?;
        Ok(Self(listener))
    }

    pub(crate) fn port(&self) -> io::Result<u16> {
        Ok(self.0.local_addr()?.port())
    }

    pub(crate) async fn run(self, state: Arc<State>, overview: OverviewClient) -> io::Result<()> {
        let host = self.0.local_addr()?.to_string();
        let server = Arc::new(Server {
            origin: format!("http://{host}"),
            host,
            state,
            overview,
        });
        let total = Arc::new(Semaphore::new(COCKPIT_CONNECTIONS));
        let preauth = Arc::new(PreauthPool::default());
        let mut connections = JoinSet::new();
        loop {
            tokio::select! {
                accepted = self.0.accept() => {
                    let Some((stream, _)) = accept::recover(accepted).await? else { continue };
                    let Ok(budget) = ConnectionBudget::reserve(&total, &preauth) else { continue };
                    connections.spawn(serve_connection(stream, server.clone(), budget));
                }
                _ = connections.join_next(), if !connections.is_empty() => {}
            }
        }
    }
}

async fn serve_connection(stream: TcpStream, server: Arc<Server>, budget: Arc<ConnectionBudget>) {
    let mode = Arc::new(Mutex::new(ReadMode::Head(RequestHead::default())));
    let (reader, writer) = stream.into_split();
    let reader = RequestReader {
        reader: BufReader::new(reader),
        mode: mode.clone(),
    };
    let writer = ResponseWriter {
        writer,
        mode: WriteMode::Head(Vec::new()),
        pending: Vec::new(),
        sent: 0,
    };
    let connection_budget = budget.clone();
    let service = service_fn(move |request: Request<Incoming>| {
        *mode.lock().expect("request read mode") = match request.body().size_hint().exact() {
            Some(0) => ReadMode::Head(RequestHead::default()),
            Some(length) => ReadMode::Body(length),
            None => ReadMode::Bytewise,
        };
        let server = server.clone();
        let budget = connection_budget.clone();
        let mode = mode.clone();
        async move {
            let reply = http::handle(&server, request, &budget).await;
            if reply.status() == StatusCode::SWITCHING_PROTOCOLS {
                *mode.lock().expect("request read mode") = ReadMode::Upgraded;
            }
            Ok::<_, io::Error>(reply)
        }
    });
    let connection = http1::Builder::new()
        .timer(TokioTimer::new())
        .header_read_timeout(COCKPIT_HEADER_TIMEOUT)
        .max_buf_size(COCKPIT_HEADER_BYTES)
        .max_headers(COCKPIT_HEADER_BYTES / 4)
        .auto_date_header(false)
        .serve_connection(TokioIo::new(tokio_io::join(reader, writer)), service)
        .with_upgrades();
    // The upgraded WebSocket task watches the same budget until it authenticates.
    tokio::select! {
        _ = connection => {}
        () = budget.ended() => {}
    }
}

enum ReadMode {
    Head(RequestHead),
    AwaitingDispatch,
    Body(u64),
    Bytewise,
    Upgraded,
}

#[derive(Default)]
struct RequestHead {
    bytes_seen: usize,
    saw_request_line: bool,
    line_has_data: bool,
}

impl RequestHead {
    fn read_prefix(&mut self, bytes: &[u8]) -> (usize, bool) {
        for (index, byte) in bytes.iter().copied().enumerate() {
            match byte {
                b'\n' => {
                    if self.saw_request_line && !self.line_has_data {
                        return (index + 1, true);
                    }
                    self.saw_request_line |= self.line_has_data;
                    self.line_has_data = false;
                }
                b'\r' => {}
                _ => self.line_has_data = true,
            }
        }
        self.bytes_seen += bytes.len();
        (bytes.len(), false)
    }
}

// Hyper checks max_buf_size only after an incomplete parse. Stop each head at
// the wire limit and leave any body or next request in the socket reader.
struct RequestReader {
    reader: BufReader<OwnedReadHalf>,
    mode: Arc<Mutex<ReadMode>>,
}

impl AsyncRead for RequestReader {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        output: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        if output.remaining() == 0 {
            return Poll::Ready(Ok(()));
        }
        let this = self.get_mut();
        let mut mode = this.mode.lock().expect("request read mode");
        let available = ready!(Pin::new(&mut this.reader).poll_fill_buf(cx))?;
        let bytes = &available[..available.len().min(output.remaining())];
        let count = match &mut *mode {
            ReadMode::Head(head) => {
                let remaining = COCKPIT_HEADER_BYTES - head.bytes_seen;
                if remaining == 0 {
                    return Poll::Ready(Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "cockpit request head exceeds byte limit",
                    )));
                }
                let (count, complete) = head.read_prefix(&bytes[..bytes.len().min(remaining)]);
                if complete {
                    *mode = ReadMode::AwaitingDispatch;
                }
                count
            }
            ReadMode::Body(remaining) => {
                let count = (bytes.len() as u64).min(*remaining);
                *remaining -= count;
                if *remaining == 0 {
                    *mode = ReadMode::Head(RequestHead::default());
                }
                count as usize
            }
            // Let Hyper find the end of a chunked body. With single-byte reads,
            // it also cannot jump over max_buf_size on the next head.
            ReadMode::Bytewise => bytes.len().min(1),
            ReadMode::Upgraded => bytes.len(),
            ReadMode::AwaitingDispatch => {
                return Poll::Ready(Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "invalid cockpit request head",
                )));
            }
        };
        output.put_slice(&bytes[..count]);
        Pin::new(&mut this.reader).consume(count);
        Poll::Ready(Ok(()))
    }
}

enum WriteMode {
    Head(Vec<u8>),
    Body(u64),
    Upgraded,
}

// Hyper answers some malformed requests itself, before the service runs and
// without the response policy. Write only response heads that carry the
// policy; any other head closes the connection without a response.
struct ResponseWriter {
    writer: OwnedWriteHalf,
    mode: WriteMode,
    pending: Vec<u8>,
    sent: usize,
}

impl ResponseWriter {
    fn poll_pending(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        while self.sent < self.pending.len() {
            let writer = Pin::new(&mut self.writer);
            let count = ready!(writer.poll_write(cx, &self.pending[self.sent..]))?;
            if count == 0 {
                return Poll::Ready(Err(io::ErrorKind::WriteZero.into()));
            }
            self.sent += count;
        }
        self.pending.clear();
        self.sent = 0;
        Poll::Ready(Ok(()))
    }
}

/// The mode after a complete response head, or None without the policy.
fn checked_head(head: &[u8]) -> Option<WriteMode> {
    let text = std::str::from_utf8(head).ok()?;
    let mut lines = text.split("\r\n");
    let status = lines.next()?;
    let mut policy = false;
    let mut length = None;
    for (name, value) in lines.filter_map(|line| line.split_once(": ")) {
        if name.eq_ignore_ascii_case("content-security-policy") {
            policy = value == http::CSP;
        } else if name.eq_ignore_ascii_case("content-length") {
            length = value.parse().ok();
        }
    }
    if !policy {
        return None;
    }
    if status.starts_with("HTTP/1.1 101 ") {
        return Some(WriteMode::Upgraded);
    }
    length.map(WriteMode::Body)
}

impl AsyncWrite for ResponseWriter {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        let this = self.get_mut();
        loop {
            ready!(this.poll_pending(cx))?;
            match &mut this.mode {
                WriteMode::Upgraded => return Pin::new(&mut this.writer).poll_write(cx, bytes),
                WriteMode::Body(0) => this.mode = WriteMode::Head(Vec::new()),
                WriteMode::Body(remaining) => {
                    let limit = (bytes.len() as u64).min(*remaining) as usize;
                    let writer = Pin::new(&mut this.writer);
                    let count = ready!(writer.poll_write(cx, &bytes[..limit]))?;
                    *remaining -= count as u64;
                    return Poll::Ready(Ok(count));
                }
                WriteMode::Head(head) => {
                    let mut taken = 0;
                    let mut complete = false;
                    for byte in bytes {
                        head.push(*byte);
                        taken += 1;
                        if head.ends_with(b"\r\n\r\n") {
                            complete = true;
                            break;
                        }
                    }
                    if head.len() > COCKPIT_HEADER_BYTES {
                        return Poll::Ready(Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "cockpit response head exceeds byte limit",
                        )));
                    }
                    if complete {
                        let head = std::mem::take(head);
                        let Some(mode) = checked_head(&head) else {
                            return Poll::Ready(Err(io::Error::new(
                                io::ErrorKind::InvalidData,
                                "cockpit response without the response policy",
                            )));
                        };
                        this.mode = mode;
                        this.pending = head;
                    }
                    return Poll::Ready(Ok(taken));
                }
            }
        }
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        ready!(this.poll_pending(cx))?;
        Pin::new(&mut this.writer).poll_flush(cx)
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        ready!(this.poll_pending(cx))?;
        Pin::new(&mut this.writer).poll_shutdown(cx)
    }
}

pub(super) fn loopback(address: SocketAddr) -> io::Result<()> {
    if address.ip() == IpAddr::V4(Ipv4Addr::LOCALHOST) {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "cockpit requires 127.0.0.1",
        ))
    }
}

/// Connections that have not yet presented a valid view token, oldest first.
#[derive(Default)]
pub(super) struct PreauthPool(Mutex<PreauthEntries>);

#[derive(Default)]
struct PreauthEntries {
    next: u64,
    entries: VecDeque<PreauthEntry>,
}

struct PreauthEntry {
    id: u64,
    origin_shown: bool,
    evict: watch::Sender<bool>,
}

impl PreauthPool {
    fn lock(&self) -> MutexGuard<'_, PreauthEntries> {
        self.0.lock().expect("pre-authentication pool mutex")
    }

    fn admit(&self) -> Option<(u64, watch::Receiver<bool>)> {
        let mut pool = self.lock();
        if pool.entries.len() >= COCKPIT_PREAUTH_CONNECTIONS {
            // A page of another site cannot send the canonical Origin, so it
            // displaces only connections that have not shown it either.
            let oldest = pool.entries.iter().position(|entry| !entry.origin_shown)?;
            let evicted = pool.entries.remove(oldest).expect("position in range");
            evicted.evict.send_replace(true);
        }
        let id = pool.next;
        pool.next += 1;
        let (evict, evicted) = watch::channel(false);
        pool.entries.push_back(PreauthEntry {
            id,
            origin_shown: false,
            evict,
        });
        Some((id, evicted))
    }

    fn take(&self, id: u64) -> bool {
        let mut pool = self.lock();
        Self::remove(&mut pool, id)
    }

    /// Remove the entry only when the time, read under the lock, is before
    /// `deadline`.
    fn take_before(&self, id: u64, deadline: Instant) -> bool {
        let mut pool = self.lock();
        Instant::now() < deadline && Self::remove(&mut pool, id)
    }

    fn remove(pool: &mut PreauthEntries, id: u64) -> bool {
        let Some(index) = pool.entries.iter().position(|entry| entry.id == id) else {
            return false;
        };
        pool.entries.remove(index);
        true
    }

    fn show_origin(&self, id: u64) {
        if let Some(entry) = self.lock().entries.iter_mut().find(|entry| entry.id == id) {
            entry.origin_shown = true;
        }
    }
}

pub(super) struct ConnectionBudget {
    _total: OwnedSemaphorePermit,
    pool: Arc<PreauthPool>,
    id: u64,
    evicted: watch::Receiver<bool>,
    deadline: Instant,
    authenticated: AtomicBool,
}

impl ConnectionBudget {
    pub(super) fn reserve(
        total: &Arc<Semaphore>,
        pool: &Arc<PreauthPool>,
    ) -> io::Result<Arc<Self>> {
        let total = total
            .clone()
            .try_acquire_owned()
            .map_err(io::Error::other)?;
        let (id, evicted) = pool
            .admit()
            .ok_or_else(|| io::Error::other("cockpit connections busy"))?;
        Ok(Arc::new(Self {
            _total: total,
            pool: pool.clone(),
            id,
            evicted,
            deadline: Instant::now() + COCKPIT_HEADER_TIMEOUT,
            authenticated: AtomicBool::new(false),
        }))
    }

    /// Leave the pre-authentication budget for a valid view token. False
    /// when the connection was evicted, or when its deadline has passed,
    /// whether or not the deadline timer has run yet.
    pub(super) fn authenticated(&self) -> bool {
        if self.authenticated.load(Ordering::SeqCst) {
            return true;
        }
        // The deadline is checked under the pool lock that removes the
        // entry, so waiting for the lock cannot carry a check made before
        // the deadline past it. Past the deadline the entry stays, and the
        // deadline timer still takes it and ends the connection.
        let taken = self.pool.take_before(self.id, self.deadline);
        self.authenticated.store(taken, Ordering::SeqCst);
        taken
    }

    pub(super) fn was_authenticated(&self) -> bool {
        self.authenticated.load(Ordering::SeqCst)
    }

    /// Exempt the connection from eviction once it sent the canonical Origin.
    pub(super) fn show_origin(&self) {
        self.pool.show_origin(self.id);
    }

    /// Resolve when the connection must close: it was evicted, or it did not
    /// authenticate within `COCKPIT_HEADER_TIMEOUT` of being accepted. This
    /// covers the wait for the first byte and the WebSocket upgrade.
    pub(super) async fn ended(&self) {
        let mut signal = self.evicted.clone();
        let evicted = async move { signal.wait_for(|evicted| *evicted).await.is_ok() };
        tokio::select! {
            evicted = evicted => {
                if evicted {
                    return;
                }
            }
            () = time::sleep_until(self.deadline) => {
                if self.pool.take(self.id) || *self.evicted.borrow() {
                    return;
                }
            }
        }
        // The entry left the pool through authentication.
        future::pending().await
    }
}

impl Drop for ConnectionBudget {
    fn drop(&mut self) {
        self.pool.take(self.id);
    }
}
