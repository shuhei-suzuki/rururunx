use super::{Server, State, http, limits::*};
use crate::cockpit::projection::OverviewClient;
use hyper::{
    Request, StatusCode,
    body::{Body, Incoming},
    server::conn::http1,
    service::service_fn,
};
use hyper_util::rt::{TokioIo, TokioTimer};
use std::{
    io,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    pin::Pin,
    sync::{Arc, Mutex},
    task::{Context, Poll, ready},
};
use tokio::{
    io::{self as tokio_io, AsyncBufRead, AsyncRead, BufReader, ReadBuf},
    net::{TcpListener, TcpStream, tcp::OwnedReadHalf},
    sync::{OwnedSemaphorePermit, Semaphore},
    task::JoinSet,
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
        let preauth = Arc::new(Semaphore::new(COCKPIT_PREAUTH_CONNECTIONS));
        let mut connections = JoinSet::new();
        loop {
            tokio::select! {
                accepted = self.0.accept() => {
                    let (stream, _) = accepted?;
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
    let service = service_fn(move |request: Request<Incoming>| {
        *mode.lock().expect("request read mode") = match request.body().size_hint().exact() {
            Some(0) => ReadMode::Head(RequestHead::default()),
            Some(length) => ReadMode::Body(length),
            None => ReadMode::Bytewise,
        };
        let server = server.clone();
        let budget = budget.clone();
        let mode = mode.clone();
        async move {
            let reply = http::handle(&server, request, &budget).await?;
            if reply.status() == StatusCode::SWITCHING_PROTOCOLS {
                *mode.lock().expect("request read mode") = ReadMode::Upgraded;
            }
            Ok::<_, io::Error>(reply)
        }
    });
    let _ = http1::Builder::new()
        .timer(TokioTimer::new())
        .header_read_timeout(COCKPIT_HEADER_TIMEOUT)
        .max_buf_size(COCKPIT_HEADER_BYTES)
        .max_headers(COCKPIT_HEADER_BYTES / 4)
        .auto_date_header(false)
        .serve_connection(TokioIo::new(tokio_io::join(reader, writer)), service)
        .with_upgrades()
        .await;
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

pub(super) struct ConnectionBudget {
    _total: OwnedSemaphorePermit,
    preauth_pool: Arc<Semaphore>,
    preauth: Mutex<Option<OwnedSemaphorePermit>>,
}

impl ConnectionBudget {
    pub(super) fn reserve(
        total: &Arc<Semaphore>,
        preauth: &Arc<Semaphore>,
    ) -> io::Result<Arc<Self>> {
        let total = total
            .clone()
            .try_acquire_owned()
            .map_err(io::Error::other)?;
        let permit = preauth
            .clone()
            .try_acquire_owned()
            .map_err(io::Error::other)?;
        Ok(Arc::new(Self {
            _total: total,
            preauth_pool: preauth.clone(),
            preauth: Mutex::new(Some(permit)),
        }))
    }

    pub(super) fn authenticated(&self) {
        self.preauth.lock().expect("connection budget mutex").take();
    }

    pub(super) fn unauthenticated(&self) -> io::Result<()> {
        let mut permit = self.preauth.lock().expect("connection budget mutex");
        if permit.is_none() {
            *permit = Some(
                self.preauth_pool
                    .clone()
                    .try_acquire_owned()
                    .map_err(io::Error::other)?,
            );
        }
        Ok(())
    }
}
