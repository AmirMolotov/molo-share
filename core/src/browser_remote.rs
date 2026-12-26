use super::{Api, Share};
use anyhow::{Context, Result};
use axum::{
    extract::{
        ConnectInfo, State,
        ws::{Message, WebSocket, WebSocketUpgrade},
    },
    http::{HeaderMap, StatusCode},
    response::Response,
};
use std::{
    net::{IpAddr, SocketAddr},
    sync::Arc,
    time::Duration,
};
use tokio::{sync::mpsc, time::timeout};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum BrowserRemoteAccess {
    Local,
    Https(IpAddr),
}

pub type BrowserRemoteHandler =
    Arc<dyn Fn(BrowserRemoteAccess, &str, BrowserRemoteChannel) -> Result<()> + Send + Sync>;

pub struct BrowserRemoteChannel {
    requests: mpsc::Receiver<String>,
    responses: mpsc::Sender<Frame>,
}

struct Frame {
    metadata: String,
    jpeg: Vec<u8>,
}

impl BrowserRemoteChannel {
    pub fn request(&mut self) -> Option<String> {
        self.requests.blocking_recv()
    }

    pub fn reply(&self, metadata: String, jpeg: Vec<u8>) -> Result<()> {
        self.responses
            .blocking_send(Frame { metadata, jpeg })
            .context("The browser closed Remote Control")
    }
}

fn access(peer: SocketAddr, port: u16, headers: &HeaderMap) -> Option<BrowserRemoteAccess> {
    if !peer.ip().is_loopback() {
        return None;
    }
    let get = |key| headers.get(key)?.to_str().ok();
    let host = get("host")?;
    let origin = get("origin")?;
    let local = format!("127.0.0.1:{port}");
    if host == local && origin == format!("http://{local}") {
        return Some(BrowserRemoteAccess::Local);
    }
    // Only the reverse proxy on this PC can vouch for the browser-facing HTTPS connection.
    let authority = host.parse::<axum::http::uri::Authority>().ok()?;
    let browser: IpAddr = get("x-forwarded-for")?.parse().ok()?;
    let lan = match browser {
        IpAddr::V4(ip) => ip.is_private() || ip.is_link_local(),
        IpAddr::V6(ip) => ip.is_unique_local() || ip.is_unicast_link_local(),
    };
    (lan && authority.as_str() == host
        && !host.contains('@')
        && origin == format!("https://{host}")
        && get("x-forwarded-proto") == Some("https"))
    .then_some(BrowserRemoteAccess::Https(browser))
}

pub(super) async fn upgrade(
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    State(share): State<Share>,
    headers: HeaderMap,
    socket: WebSocketUpgrade,
) -> Api<Response> {
    let access = access(peer, share.port, &headers).ok_or((
        StatusCode::FORBIDDEN,
        "Use a trusted HTTPS link or the local Molo Share app.",
    ))?;
    let handler = share.browser_remote.read().unwrap().clone().ok_or((
        StatusCode::SERVICE_UNAVAILABLE,
        "Remote Control is unavailable.",
    ))?;
    let slot = share
        .browser_remote_slot
        .clone()
        .try_acquire_owned()
        .map_err(|_| {
            (
                StatusCode::CONFLICT,
                "A browser Remote Control session is already open.",
            )
        })?;
    Ok(socket
        .max_message_size(64 * 1024)
        .max_frame_size(64 * 1024)
        .on_upgrade(move |socket| async move {
            run(socket, handler, access).await;
            drop(slot);
        }))
}

async fn run(mut socket: WebSocket, handler: BrowserRemoteHandler, access: BrowserRemoteAccess) {
    let Ok(Some(Ok(Message::Text(code)))) = timeout(Duration::from_secs(8), socket.recv()).await
    else {
        return;
    };
    if code.len() > 512 || !code.starts_with("MOLODESK:") {
        return;
    }
    let (requests, receive) = mpsc::channel(1);
    let (send, mut responses) = mpsc::channel(1);
    let worker = tokio::task::spawn_blocking(move || {
        let channel = BrowserRemoteChannel {
            requests: receive,
            responses: send,
        };
        handler(access, code.as_str(), channel)
    });
    loop {
        tokio::select! {
            incoming = socket.recv() => match incoming {
                Some(Ok(Message::Text(request))) => {
                    if requests.try_send(request.to_string()).is_err() { break; }
                }
                Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
                _ => break,
            },
            outgoing = responses.recv() => {
                let Some(frame) = outgoing else {
                    if let Ok(Err(error)) = worker.await {
                        let error = serde_json::json!({"error": error.to_string()});
                        let _ = timeout(Duration::from_secs(4), socket.send(Message::Text(error.to_string().into()))).await;
                    }
                    return;
                };
                let sent = timeout(Duration::from_secs(4), async {
                    socket.send(Message::Text(frame.metadata.into())).await?;
                    if !frame.jpeg.is_empty() {
                        socket.send(Message::Binary(frame.jpeg.into())).await?;
                    }
                    Ok::<_, axum::Error>(())
                }).await;
                if !matches!(sent, Ok(Ok(()))) { break; }
            }
        }
    }
    drop(requests);
    drop(responses);
    let _ = worker.await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::{
        connect_async,
        tungstenite::{Message as ClientMessage, client::IntoClientRequest},
    };

    #[test]
    fn browser_requires_same_origin_on_loopback_or_https_proxy() {
        let local = "127.0.0.1:8080".parse().unwrap();
        let remote: SocketAddr = "192.168.1.20:8080".parse().unwrap();
        let mut headers = HeaderMap::new();
        headers.insert("host", "127.0.0.1:48732".parse().unwrap());
        headers.insert("origin", "http://127.0.0.1:48732".parse().unwrap());
        assert!(access(local, 48732, &headers) == Some(BrowserRemoteAccess::Local));
        headers.insert("origin", "https://unrelated.example".parse().unwrap());
        assert!(access(local, 48732, &headers).is_none());
        headers.insert("host", "molo.home:8443".parse().unwrap());
        headers.insert("origin", "https://molo.home:8443".parse().unwrap());
        assert!(access(local, 48732, &headers).is_none());
        headers.insert("x-forwarded-proto", "https".parse().unwrap());
        headers.insert("x-forwarded-for", "192.168.1.20".parse().unwrap());
        assert!(access(local, 48732, &headers) == Some(BrowserRemoteAccess::Https(remote.ip())));
        assert!(access(remote, 48732, &headers).is_none());
    }

    #[tokio::test]
    async fn browser_websocket_pairs_and_relays_frames() {
        let directory = tempfile::tempdir().unwrap();
        let share = Share::start(directory.path().join("Inbox"), 0).unwrap();
        share.set_browser_remote(Arc::new(|access, code, mut channel| {
            assert!(access == BrowserRemoteAccess::Local);
            assert_eq!(code, "MOLODESK:fixture");
            channel.reply(r#"{"ready":true}"#.into(), Vec::new())?;
            assert_eq!(channel.request().as_deref(), Some(r#"{"input":[]}"#));
            channel.reply(r#"{"jpeg":4}"#.into(), vec![255, 216, 255, 217])?;
            Ok(())
        }));
        timeout(Duration::from_secs(8), async {
            let host = format!("127.0.0.1:{}", share.port);
            let mut request = format!("ws://{host}/app/browser-remote")
                .into_client_request()
                .unwrap();
            request
                .headers_mut()
                .insert("origin", format!("http://{host}").parse().unwrap());
            let (mut socket, _) = connect_async(request).await.unwrap();
            socket
                .send(ClientMessage::Text("MOLODESK:fixture".into()))
                .await
                .unwrap();
            assert_eq!(
                socket.next().await.unwrap().unwrap().into_text().unwrap(),
                r#"{"ready":true}"#
            );
            socket
                .send(ClientMessage::Text(r#"{"input":[]}"#.into()))
                .await
                .unwrap();
            assert_eq!(
                socket.next().await.unwrap().unwrap().into_text().unwrap(),
                r#"{"jpeg":4}"#
            );
            assert_eq!(
                socket.next().await.unwrap().unwrap().into_data().as_ref(),
                &[255, 216, 255, 217]
            );
        })
        .await
        .unwrap();
    }
}
