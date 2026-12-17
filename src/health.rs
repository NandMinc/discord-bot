//! A tiny HTTP health check for the host's deploy script, which only knows how to ask a web address whether a new
//! version works. `GET /health` answers 200 while the bot is connected to Discord and 503 otherwise; every other
//! path is a 404. It serves nothing else and never shows the token or any user data. The host publishes the port on
//! 127.0.0.1 only.
//!
//! Hand-written on tokio's `TcpListener` rather than a web framework: one fixed path doesn't need one.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

/// Whether the bot is connected to Discord. Set by the gateway events in `main.rs`, read by the health check.
#[derive(Clone, Default)]
pub struct Ready(Arc<AtomicBool>);

impl Ready {
    pub fn set(&self, connected: bool) {
        self.0.store(connected, Ordering::Relaxed);
    }

    pub fn get(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

/// The full HTTP response for a request whose first line is `request_line`.
pub fn response(request_line: &str, ready: bool) -> String {
    let mut parts = request_line.split_whitespace();
    let (method, path) = (parts.next(), parts.next());
    let (status, body) = match (method, path) {
        (Some("GET" | "HEAD"), Some("/health")) if ready => ("200 OK", "ok\n"),
        (Some("GET" | "HEAD"), Some("/health")) => ("503 Service Unavailable", "not connected to Discord\n"),
        _ => ("404 Not Found", "not found\n"),
    };
    let body = if method == Some("HEAD") { "" } else { body };
    format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\n\
         Cache-Control: no-store\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

/// Answers health checks on `listener` until the process ends.
pub async fn serve(listener: TcpListener, ready: Ready) {
    loop {
        let Ok((mut stream, _)) = listener.accept().await else {
            continue;
        };
        let ready = ready.clone();
        tokio::spawn(async move {
            // Only the request line matters; 1 KiB covers it, and a slow or silent client can't hold the task.
            let mut buf = [0u8; 1024];
            let read = tokio::time::timeout(std::time::Duration::from_secs(5), stream.read(&mut buf)).await;
            let Ok(Ok(n)) = read else { return };
            let text = String::from_utf8_lossy(&buf[..n]);
            let line = text.lines().next().unwrap_or("");
            let _ = stream.write_all(response(line, ready.get()).as_bytes()).await;
            let _ = stream.shutdown().await;
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(response: &str) -> &str {
        response.lines().next().unwrap()
    }

    #[test]
    fn health_is_503_until_connected_then_200() {
        assert_eq!(
            status(&response("GET /health HTTP/1.1", false)),
            "HTTP/1.1 503 Service Unavailable"
        );
        assert_eq!(status(&response("GET /health HTTP/1.1", true)), "HTTP/1.1 200 OK");
    }

    #[test]
    fn other_paths_and_methods_are_404() {
        for line in [
            "GET / HTTP/1.1",
            "GET /healthz HTTP/1.1",
            "POST /health HTTP/1.1",
            "",
            "garbage",
        ] {
            assert_eq!(status(&response(line, true)), "HTTP/1.1 404 Not Found", "{line:?}");
        }
    }

    #[test]
    fn head_has_no_body_but_the_same_status() {
        let r = response("HEAD /health HTTP/1.1", true);
        assert_eq!(status(&r), "HTTP/1.1 200 OK");
        assert!(r.ends_with("\r\n\r\n"));
        assert!(r.contains("Content-Length: 0\r\n"));
    }

    #[test]
    fn content_length_matches_the_body() {
        let r = response("GET /health HTTP/1.1", false);
        let (head, body) = r.split_once("\r\n\r\n").unwrap();
        assert!(head.contains(&format!("Content-Length: {}\r\n", body.len())));
    }

    // Over a real socket on 127.0.0.1 (no Discord involved): the flag flips the answer.
    #[tokio::test]
    async fn serves_over_tcp_and_follows_the_flag() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let ready = Ready::default();
        tokio::spawn(serve(listener, ready.clone()));

        async fn get(addr: std::net::SocketAddr) -> String {
            let mut s = tokio::net::TcpStream::connect(addr).await.unwrap();
            s.write_all(b"GET /health HTTP/1.1\r\nHost: x\r\n\r\n").await.unwrap();
            let mut out = String::new();
            s.read_to_string(&mut out).await.unwrap();
            out
        }

        assert!(get(addr).await.starts_with("HTTP/1.1 503"));
        ready.set(true);
        assert!(get(addr).await.starts_with("HTTP/1.1 200"));
        ready.set(false);
        assert!(get(addr).await.starts_with("HTTP/1.1 503"));
    }
}
