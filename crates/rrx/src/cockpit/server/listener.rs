use super::{Server, State, http, limits::*};
use crate::cockpit::projection::OverviewClient;
use hyper::{server::conn::http1, service::service_fn};
use hyper_util::rt::{TokioIo, TokioTimer};
use std::{
    io,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    sync::{Arc, Mutex},
};
use tokio::{
    net::TcpListener,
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
                    let server = server.clone();
                    connections.spawn(async move {
                        let service = service_fn(move |request| {
                            let server = server.clone();
                            let budget = budget.clone();
                            async move { http::handle(&server, request, &budget).await }
                        });
                        // Hyper's HTTP/1 read buffer is also the request head ceiling.
                        // The timer applies on keep-alive connections as well.
                        let _ = http1::Builder::new()
                            .timer(TokioTimer::new())
                            .header_read_timeout(COCKPIT_HEADER_TIMEOUT)
                            .max_buf_size(COCKPIT_HEADER_BYTES)
                            .max_headers(COCKPIT_HEADER_BYTES / 4)
                            .auto_date_header(false)
                            .serve_connection(TokioIo::new(stream), service)
                            .with_upgrades()
                            .await;
                    });
                }
                _ = connections.join_next(), if !connections.is_empty() => {}
            }
        }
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
