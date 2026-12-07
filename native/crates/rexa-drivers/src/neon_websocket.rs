//! Neon serverless transport used by the Tauri app's Neon Pool. The proxy
//! carries PostgreSQL packets in binary WebSocket frames at /v2 over HTTPS.

use anyhow::{Context, Result, ensure};
use futures_util::{Sink, Stream};
use std::io;
use std::pin::Pin;
use std::task::{Context as TaskContext, Poll, ready};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::{Bytes, Message};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async};
use url::Url;

pub(super) fn endpoint(uri: &str) -> Result<Url> {
    let uri = Url::parse(uri).context("Invalid Neon connection URI")?;
    let host = uri.host_str().context("Neon connection URI has no host")?;
    ensure!(
        host.ends_with(".neon.tech") || host.ends_with(".neon.build"),
        "Neon connection URI has an unexpected host"
    );
    // Construct independently of the database URI so credentials, options,
    // and the PostgreSQL port cannot be copied into the WebSocket request.
    Ok(Url::parse(&format!("wss://{host}/v2"))?)
}

pub(super) async fn connect(endpoint: &Url) -> Result<NeonStream<MaybeTlsStream<TcpStream>>> {
    let (socket, _) = connect_async(endpoint.as_str())
        .await
        .context("Opening Neon WebSocket on port 443")?;
    Ok(NeonStream {
        socket,
        pending: Bytes::new(),
    })
}

pub(super) struct NeonStream<S> {
    socket: WebSocketStream<S>,
    pending: Bytes,
}

impl<S: AsyncRead + AsyncWrite + Unpin> AsyncRead for NeonStream<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut TaskContext<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        if buf.remaining() == 0 {
            return Poll::Ready(Ok(()));
        }
        while self.pending.is_empty() {
            match ready!(Pin::new(&mut self.socket).poll_next(cx))
                .transpose()
                .map_err(io::Error::other)?
            {
                Some(Message::Binary(bytes)) => self.pending = bytes,
                Some(Message::Close(_)) | None => return Poll::Ready(Ok(())),
                Some(Message::Text(_)) => {
                    return Poll::Ready(Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "Neon WebSocket returned a text frame",
                    )));
                }
                Some(_) => {}
            }
        }
        let count = buf.remaining().min(self.pending.len());
        buf.put_slice(&self.pending.split_to(count));
        Poll::Ready(Ok(()))
    }
}

impl<S: AsyncRead + AsyncWrite + Unpin> AsyncWrite for NeonStream<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut TaskContext<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let mut socket = Pin::new(&mut self.socket);
        ready!(socket.as_mut().poll_ready(cx)).map_err(io::Error::other)?;
        socket
            .start_send(Message::Binary(Bytes::copy_from_slice(buf)))
            .map_err(io::Error::other)?;
        Poll::Ready(Ok(buf.len()))
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.socket)
            .poll_flush(cx)
            .map_err(io::Error::other)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.socket)
            .poll_close(cx)
            .map_err(io::Error::other)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::{SinkExt, StreamExt};
    use tokio::io::{AsyncReadExt, AsyncWriteExt, duplex};
    use tokio_tungstenite::tungstenite::protocol::Role;

    #[test]
    fn uses_the_neon_websocket_endpoint_without_database_credentials() {
        let uri = "postgresql://user:password@ep-example-pooler.region.aws.neon.tech:5432/db?sslmode=require";
        assert_eq!(
            endpoint(uri).unwrap().as_str(),
            "wss://ep-example-pooler.region.aws.neon.tech/v2"
        );
        assert!(endpoint("postgresql://user@neon.tech.example.com/db").is_err());
    }

    #[tokio::test]
    async fn preserves_postgres_bytes_across_websocket_frames() {
        let (client_io, server_io) = duplex(1024);
        let server = tokio::spawn(async move {
            let mut socket = WebSocketStream::from_raw_socket(server_io, Role::Server, None).await;
            assert_eq!(
                socket.next().await.unwrap().unwrap().into_data(),
                b"startup"[..]
            );
            socket
                .send(Message::Binary(Bytes::from_static(b"res")))
                .await
                .unwrap();
            socket
                .send(Message::Binary(Bytes::from_static(b"ponse")))
                .await
                .unwrap();
        });
        let socket = WebSocketStream::from_raw_socket(client_io, Role::Client, None).await;
        let mut stream = NeonStream {
            socket,
            pending: Bytes::new(),
        };
        stream.write_all(b"startup").await.unwrap();
        stream.flush().await.unwrap();
        let mut response = [0; 8];
        stream.read_exact(&mut response).await.unwrap();
        assert_eq!(&response, b"response");
        server.await.unwrap();
    }
}
