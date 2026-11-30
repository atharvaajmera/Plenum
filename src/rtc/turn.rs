//! Shared TURN credential fetch against the relay's `/turn-credentials`
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crate::rtc::resolve::{RELAY_HOST, fallback_applies, get_fallback_ips};
use crate::signaling::IceServer;

const FETCH_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(serde::Deserialize)]
struct TurnCredentialsResponse {
    username: String,
    credential: String,
    urls: Vec<String>,
}

fn turn_credentials_url(relay_server_url: &str, peer_id: &str) -> Option<reqwest::Url> {
    let trimmed = relay_server_url.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut url = reqwest::Url::parse(trimmed).ok()?;
    let https_scheme = match url.scheme() {
        "wss" | "https" => "https",
        "ws" | "http" => "http",
        _ => "https",
    };
    url.set_scheme(https_scheme).ok()?;
    url.set_path("/turn-credentials");
    url.set_query(Some(&format!("peer_id={peer_id}")));
    Some(url)
}

async fn fetch_with_client(client: reqwest::Client, url: reqwest::Url) -> Option<IceServer> {
    let resp = client.get(url).send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    match resp.json::<TurnCredentialsResponse>().await {
        Ok(creds) if !creds.urls.is_empty() => Some(IceServer {
            urls: creds.urls,
            username: Some(creds.username),
            credential: Some(creds.credential),
        }),
        _ => None,
    }
}

pub async fn fetch_turn_credentials(relay_server_url: &str, peer_id: &str) -> Option<IceServer> {
    let url = turn_credentials_url(relay_server_url, peer_id)?;

    if let Ok(client) = reqwest::Client::builder().no_proxy().timeout(FETCH_TIMEOUT).build() {
        if let Some(server) = fetch_with_client(client, url.clone()).await {
            return Some(server);
        }
    }

    if !fallback_applies(relay_server_url) {
        return None;
    }

    for ip_str in get_fallback_ips() {
        if let Ok(ip) = ip_str.parse::<IpAddr>() {
            if let Ok(client) = reqwest::Client::builder()
                .timeout(FETCH_TIMEOUT)
                .resolve(RELAY_HOST, SocketAddr::new(ip, 443))
                .build()
            {
                if let Some(mut server) = fetch_with_client(client, url.clone()).await {
                    server.urls = server
                        .urls
                        .into_iter()
                        .map(|u| crate::rtc::resolve::rewrite_host_to_target_ip(&u, &ip_str))
                        .collect();
                    return Some(server);
                }
            }
        }
    }
    None
}

pub fn fetch_turn_credentials_blocking(relay_server_url: &str, peer_id: &str) -> Option<IceServer> {
    fetch_turn_credentials_blocking_cancellable(
        relay_server_url,
        peer_id,
        Arc::new(AtomicBool::new(false)),
    )
}

pub fn fetch_turn_credentials_blocking_cancellable(
    relay_server_url: &str,
    peer_id: &str,
    cancel: Arc<AtomicBool>,
) -> Option<IceServer> {
    if cancel.load(Ordering::Relaxed) {
        return None;
    }
    let relay_server_url = relay_server_url.to_string();
    let peer_id = peer_id.to_string();
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .ok()?;
        runtime.block_on(async {
            tokio::select! {
                biased;
                _ = async {
                    while !cancel.load(Ordering::Relaxed) {
                        tokio::time::sleep(Duration::from_millis(25)).await;
                    }
                } => None,
                server = fetch_turn_credentials(&relay_server_url, &peer_id) => server,
            }
        })
    })
    .join()
    .ok()
    .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn derives_https_endpoint_from_wss_url() {
        let url = turn_credentials_url("wss://relay.plenumonline.me/ws", "peer-1").unwrap();
        assert_eq!(
            url.as_str(),
            "https://relay.plenumonline.me/turn-credentials?peer_id=peer-1"
        );
    }

    #[test]
    fn derives_http_endpoint_from_ws_url() {
        let url = turn_credentials_url("ws://localhost:8080/ws", "p").unwrap();
        assert_eq!(
            url.as_str(),
            "http://localhost:8080/turn-credentials?peer_id=p"
        );
    }

    #[test]
    fn empty_relay_url_yields_none() {
        assert!(turn_credentials_url("", "p").is_none());
        assert!(turn_credentials_url("   ", "p").is_none());
    }

    #[test]
    fn cancelled_lookup_does_not_start_network_work() {
        assert!(
            fetch_turn_credentials_blocking_cancellable(
                "ws://127.0.0.1:1/ws",
                "cancelled-peer",
                Arc::new(AtomicBool::new(true)),
            )
            .is_none()
        );
    }

    #[test]
    fn cancellable_lookup_still_returns_turn_credentials() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::time::Instant;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("ws://{}/ws", listener.local_addr().unwrap());
        listener.set_nonblocking(true).unwrap();
        let server = std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(5);
            while Instant::now() < deadline {
                if let Ok((mut stream, _)) = listener.accept() {
                    stream.set_nonblocking(false).unwrap();
                    stream
                        .set_read_timeout(Some(Duration::from_secs(1)))
                        .unwrap();
                    let _ = stream.read(&mut [0; 4096]).unwrap();
                    let body = r#"{"username":"test-user","credential":"test-only","urls":["turn:127.0.0.1:3478"]}"#;
                    write!(stream,
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(), body,
                    ).unwrap();
                    return;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            panic!("TURN request never arrived");
        });
        let fetched = fetch_turn_credentials_blocking_cancellable(
            &url,
            "test-peer",
            Arc::new(AtomicBool::new(false)),
        );
        server.join().unwrap();
        let fetched = fetched.expect("successful TURN lookup");
        assert_eq!(fetched.urls, ["turn:127.0.0.1:3478"]);
        assert_eq!(fetched.username.as_deref(), Some("test-user"));
        assert_eq!(fetched.credential.as_deref(), Some("test-only"));
    }
}
