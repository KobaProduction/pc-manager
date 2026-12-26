use std::{io, net::SocketAddr, sync::Arc, time::Duration};

use axum::{Extension, Router};
use hyper::server::conn::http1;
use hyper_util::{
    rt::{TokioIo, TokioTimer},
    service::TowerToHyperService,
};
use rustls::ServerConfig;
use tokio::{
    io::{AsyncRead, AsyncWrite},
    net::TcpListener,
    task::{JoinHandle, JoinSet},
    time::timeout,
};
use tokio_rustls::TlsAcceptor;

use super::gateway::Peer;

pub struct Listener {
    task: JoinHandle<io::Result<()>>,
}

impl Listener {
    pub async fn start(
        address: SocketAddr,
        router: Router,
        tls: Option<Arc<ServerConfig>>,
    ) -> io::Result<Self> {
        let socket = TcpListener::bind(address).await?;
        let task = tokio::spawn(service(socket, router, tls.map(TlsAcceptor::from)));
        Ok(Self { task })
    }

    /// Wait for Tokio to release the port before a replacement binds it.
    pub async fn stop(&mut self) {
        self.task.abort();
        let _ = (&mut self.task).await;
    }

    pub fn running(&self) -> bool {
        !self.task.is_finished()
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn service(
    listener: TcpListener,
    router: Router,
    tls: Option<TlsAcceptor>,
) -> io::Result<()> {
    let mut connections = JoinSet::new();
    loop {
        tokio::select! {
            connected = listener.accept(), if connections.len() < 16 => {
                let (stream, remote) = connected?;
                let local = stream.local_addr()?;
                let router = router.clone().layer(Extension(Peer { remote, local }));
                connections.spawn(serve(stream,router,tls.clone()));
            }
            _ = connections.join_next(), if !connections.is_empty() => {}
        }
    }
}

async fn serve(stream: tokio::net::TcpStream, router: Router, tls: Option<TlsAcceptor>) {
    if let Some(tls) = tls {
        if let Ok(Ok(stream)) = timeout(Duration::from_secs(5), tls.accept(stream)).await {
            connection(stream, router).await;
        }
    } else {
        connection(stream, router).await;
    }
}

async fn connection(stream: impl AsyncRead + AsyncWrite + Unpin + Send + 'static, router: Router) {
    let mut builder = http1::Builder::new();
    builder
        .timer(TokioTimer::new())
        .header_read_timeout(Duration::from_secs(5))
        .max_buf_size(65_536)
        .keep_alive(false);
    let connection = builder
        .serve_connection(TokioIo::new(stream), TowerToHyperService::new(router))
        .with_upgrades();
    let _ = timeout(Duration::from_secs(20), connection).await;
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn stopping_releases_the_bound_port_before_returning() {
        let socket = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = socket.local_addr().unwrap();
        let mut listener = Listener {
            task: tokio::spawn(service(socket, Router::new(), None)),
        };
        listener.stop().await;
        let mut replacement = Listener::start(address, Router::new(), None).await.unwrap();
        replacement.stop().await;
    }
}
