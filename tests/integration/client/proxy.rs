//! Integration tests for proxy routing, scheme scoping, authentication, and no-proxy bypasses.
//!
//! A minimal raw TCP listener stands in for the proxy because `wiremock` cannot speak
//! HTTP `CONNECT` tunnels: each test asserts the exact request line and headers observed
//! on the wire without external network traffic or timing-dependent sleeps.

use std::net::SocketAddr;
use std::time::Duration;

use assert_matches::assert_matches;
use pretty_assertions::assert_eq;
use reqwest::StatusCode;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
#[cfg(any(feature = "default", feature = "rustls"))]
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio::time;
#[cfg(any(feature = "default", feature = "rustls"))]
use yt_dlp::client::proxy::ProxyScope;
use yt_dlp::client::proxy::{ProxyConfig, ProxyType};
use yt_dlp::error::Error;
use yt_dlp::utils::http::create_http_client;

/// Loopback bind address with OS-assigned ephemeral port.
const LOOPBACK_BIND_ADDR: &str = "127.0.0.1:0";
/// Byte count indicating EOF on `AsyncBufReadExt::read_line`.
const EOF_READ_LEN: usize = 0;
/// Budget for outbound HTTP requests against local stand-in servers.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);
/// Budget for observing an accepted connection or captured request.
const CAPTURE_TIMEOUT: Duration = Duration::from_secs(5);

/// RFC 2606 `.invalid` HTTP URL for verifying proxy-form `GET` routing.
const HTTP_VIDEO_URL: &str = "http://example.invalid/video";
const EXPECTED_HTTP_VIDEO_LINE: &str = "GET http://example.invalid/video HTTP/1.1";
/// HTTP header carrying the target authority.
const HOST_HEADER: &str = "Host";
/// Expected `Host` header value for `HTTP_VIDEO_URL`.
const EXAMPLE_INVALID_HOST: &str = "example.invalid";

/// Malformed proxy URL rejected during HTTP client construction.
const INVALID_PROXY_URL: &str = "http://[::1";
/// Context string emitted by `build_http_client` when proxy parsing fails.
const EXPECTED_INVALID_PROXY_CONTEXT: &str = "Invalid proxy configuration";

/// Standard 502 response returned by the stand-in proxy so CONNECT tunnels fail cleanly.
const BAD_GATEWAY_RESPONSE: &[u8] = b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";

/// RFC 2606 `.invalid` HTTPS URL used to verify `CONNECT` tunneling.
#[cfg(any(feature = "default", feature = "rustls"))]
const HTTPS_TARGET_URL: &str = "https://example.invalid/";
/// Expected `CONNECT` request line for `HTTPS_TARGET_URL`.
#[cfg(any(feature = "default", feature = "rustls"))]
const EXPECTED_CONNECT_LINE: &str = "CONNECT example.invalid:443 HTTP/1.1";

/// Additional RFC 2606 `.invalid` HTTP URLs used by TLS-gated scope tests.
#[cfg(any(feature = "default", feature = "rustls"))]
const HTTP_PLAIN_URL: &str = "http://example.invalid/plain";
#[cfg(any(feature = "default", feature = "rustls"))]
const EXPECTED_HTTP_PLAIN_LINE: &str = "GET http://example.invalid/plain HTTP/1.1";
#[cfg(any(feature = "default", feature = "rustls"))]
const HTTP_PROXIED_URL: &str = "http://example.invalid/proxied";
#[cfg(any(feature = "default", feature = "rustls"))]
const EXPECTED_HTTP_PROXIED_LINE: &str = "GET http://example.invalid/proxied HTTP/1.1";
#[cfg(any(feature = "default", feature = "rustls"))]
const HTTP_SENTINEL_URL: &str = "http://example.invalid/after-bypass";
#[cfg(any(feature = "default", feature = "rustls"))]
const EXPECTED_HTTP_SENTINEL_LINE: &str = "GET http://example.invalid/after-bypass HTTP/1.1";

/// Loopback host used for zero-DNS bypass tests.
#[cfg(any(feature = "default", feature = "rustls"))]
const LOCALHOST_IP: &str = "127.0.0.1";
/// RFC 2606 `.invalid` HTTPS URL used as the proxied sentinel after a `no_proxy` bypass.
#[cfg(any(feature = "default", feature = "rustls"))]
const PROXIED_HTTPS_URL: &str = "https://proxied.invalid/";
/// Expected `CONNECT` request line for `PROXIED_HTTPS_URL`.
#[cfg(any(feature = "default", feature = "rustls"))]
const EXPECTED_PROXIED_CONNECT_LINE: &str = "CONNECT proxied.invalid:443 HTTP/1.1";
/// Expected origin-form `GET` request line when bypassing the proxy directly to the origin server.
#[cfg(any(feature = "default", feature = "rustls"))]
const EXPECTED_DIRECT_GET_LINE: &str = "GET /direct HTTP/1.1";

/// Proxy authentication credentials containing `@` and a space to verify raw Basic encoding.
#[cfg(any(feature = "default", feature = "rustls"))]
const AUTH_USERNAME: &str = "alice";
#[cfg(any(feature = "default", feature = "rustls"))]
const AUTH_PASSWORD: &str = "p@ss word";
/// Base64 of `"alice:p@ss word"` prefixed with `"Basic "`.
#[cfg(any(feature = "default", feature = "rustls"))]
const EXPECTED_PROXY_AUTH_VALUE: &str = "Basic YWxpY2U6cEBzcyB3b3Jk";
/// HTTP header name carrying proxy basic credentials.
#[cfg(any(feature = "default", feature = "rustls"))]
const PROXY_AUTHORIZATION_HEADER: &str = "Proxy-Authorization";

/// Standard 200 response returned by the direct origin stand-in server.
#[cfg(any(feature = "default", feature = "rustls"))]
const OK_RESPONSE: &[u8] = b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok";
/// Expected response body for `OK_RESPONSE`.
#[cfg(any(feature = "default", feature = "rustls"))]
const OK_BODY: &str = "ok";

/// Captured HTTP request head observed by a stand-in TCP server.
#[derive(Debug, Clone, PartialEq, Eq)]
struct CapturedRequest {
    request_line: String,
    headers: Vec<String>,
}

impl CapturedRequest {
    fn header_value(&self, expected_name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find_map(|line| parse_header_value(line, expected_name))
    }
}

/// Minimal TCP stand-in server that drains each HTTP request head cleanly before replying.
struct StandInServer {
    addr: SocketAddr,
    rx: mpsc::UnboundedReceiver<CapturedRequest>,
    task: JoinHandle<()>,
}

impl StandInServer {
    async fn spawn(response: &'static [u8]) -> Self {
        let listener = TcpListener::bind(LOOPBACK_BIND_ADDR)
            .await
            .expect("bind stand-in TCP listener");
        let addr = listener.local_addr().expect("stand-in local addr");
        let (tx, rx) = mpsc::unbounded_channel();
        let task = tokio::spawn(serve_connections(listener, response, tx));
        Self { addr, rx, task }
    }

    fn proxy_url(&self) -> String {
        format!("http://{}", self.addr)
    }

    #[cfg(any(feature = "default", feature = "rustls"))]
    fn port(&self) -> u16 {
        self.addr.port()
    }

    async fn next_request(&mut self) -> CapturedRequest {
        time::timeout(CAPTURE_TIMEOUT, self.rx.recv())
            .await
            .expect("timed out waiting for stand-in request")
            .expect("stand-in channel closed before receiving request")
    }
}

impl Drop for StandInServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Direct TCP listener that proves a client connected directly without speaking TLS.
#[cfg(any(feature = "default", feature = "rustls"))]
struct DirectAcceptProbe {
    addr: SocketAddr,
    accepted_rx: oneshot::Receiver<()>,
    task: JoinHandle<()>,
}

#[cfg(any(feature = "default", feature = "rustls"))]
impl DirectAcceptProbe {
    async fn spawn() -> Self {
        let listener = TcpListener::bind(LOOPBACK_BIND_ADDR)
            .await
            .expect("bind direct origin probe");
        let addr = listener.local_addr().expect("direct origin local addr");
        let (accepted_tx, accepted_rx) = oneshot::channel();
        let task = tokio::spawn(accept_single_connection(listener, accepted_tx));
        Self {
            addr,
            accepted_rx,
            task,
        }
    }

    fn port(&self) -> u16 {
        self.addr.port()
    }

    async fn wait_for_connection(&mut self) {
        time::timeout(CAPTURE_TIMEOUT, &mut self.accepted_rx)
            .await
            .expect("timed out waiting for direct origin connection")
            .expect("direct origin probe closed without accepting a connection");
    }
}

#[cfg(any(feature = "default", feature = "rustls"))]
impl Drop for DirectAcceptProbe {
    fn drop(&mut self) {
        self.task.abort();
    }
}

fn parse_header_value<'a>(line: &'a str, expected_name: &str) -> Option<&'a str> {
    let (name, value) = line.split_once(':')?;
    name.eq_ignore_ascii_case(expected_name).then(|| value.trim())
}

#[cfg(any(feature = "default", feature = "rustls"))]
async fn accept_single_connection(listener: TcpListener, accepted_tx: oneshot::Sender<()>) {
    if let Ok((stream, _)) = listener.accept().await {
        let _ = accepted_tx.send(());
        drop(stream);
    }
}

async fn serve_connections(listener: TcpListener, response: &'static [u8], tx: mpsc::UnboundedSender<CapturedRequest>) {
    while let Ok((socket, _)) = listener.accept().await {
        handle_connection(socket, response, &tx).await;
    }
}

async fn handle_connection(socket: TcpStream, response: &'static [u8], tx: &mpsc::UnboundedSender<CapturedRequest>) {
    let mut reader = BufReader::new(socket);
    let Some(captured) = read_request_head(&mut reader).await else {
        return;
    };
    let _ = tx.send(captured);
    let _ = reader.get_mut().write_all(response).await;
    let _ = reader.get_mut().shutdown().await;
}

async fn read_request_head(reader: &mut BufReader<TcpStream>) -> Option<CapturedRequest> {
    let mut request_line = String::new();
    if reader.read_line(&mut request_line).await.ok()? == EOF_READ_LEN {
        return None;
    }

    let mut headers = Vec::new();
    loop {
        let mut line = String::new();
        let read = reader.read_line(&mut line).await.ok()?;
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if read == EOF_READ_LEN || trimmed.is_empty() {
            break;
        }
        headers.push(trimmed.to_owned());
    }

    Some(CapturedRequest {
        request_line: request_line.trim_end_matches(['\r', '\n']).to_owned(),
        headers,
    })
}

// ============================== Default scope routing ==============================

#[cfg(any(feature = "default", feature = "rustls"))]
#[tokio::test]
async fn http_proxy_default_scope_routes_https_via_connect() {
    let mut stand_in = StandInServer::spawn(BAD_GATEWAY_RESPONSE).await;
    let proxy = ProxyConfig::new(ProxyType::Http, stand_in.proxy_url());
    let client = create_http_client(Some(&proxy)).expect("client builds");

    let result = client.get(HTTPS_TARGET_URL).timeout(REQUEST_TIMEOUT).send().await;
    assert!(result.is_err(), "CONNECT rejected with 502 must fail the request");

    let captured = stand_in.next_request().await;
    assert_eq!(captured.request_line, EXPECTED_CONNECT_LINE);
}

#[tokio::test]
async fn http_proxy_default_scope_routes_http_requests() {
    let mut stand_in = StandInServer::spawn(BAD_GATEWAY_RESPONSE).await;
    let proxy = ProxyConfig::new(ProxyType::Http, stand_in.proxy_url());
    let client = create_http_client(Some(&proxy)).expect("client builds");

    let response = client
        .get(HTTP_VIDEO_URL)
        .timeout(REQUEST_TIMEOUT)
        .send()
        .await
        .expect("HTTP request through proxy returns stand-in status");
    assert_eq!(response.status(), StatusCode::BAD_GATEWAY);

    let captured = stand_in.next_request().await;
    assert_eq!(captured.request_line, EXPECTED_HTTP_VIDEO_LINE);
    assert_eq!(captured.header_value(HOST_HEADER), Some(EXAMPLE_INVALID_HOST));
}

#[cfg(any(feature = "default", feature = "rustls"))]
#[tokio::test]
async fn https_proxy_default_scope_routes_http_and_https() {
    let mut stand_in = StandInServer::spawn(BAD_GATEWAY_RESPONSE).await;
    // Points `ProxyType::Https` at the plaintext `http://` stand-in URL because `reqwest`
    // speaks the proxy URL's transport scheme while `ProxyConfig` dispatches on `scope`,
    // proving `ProxyType::Https` now routes `http://` requests too via default `ProxyScope::All`.
    let proxy = ProxyConfig::new(ProxyType::Https, stand_in.proxy_url());
    let client = create_http_client(Some(&proxy)).expect("client builds");

    let http_response = client
        .get(HTTP_PLAIN_URL)
        .timeout(REQUEST_TIMEOUT)
        .send()
        .await
        .expect("HTTP request through ProxyType::Https returns stand-in status");
    assert_eq!(http_response.status(), StatusCode::BAD_GATEWAY);
    let http_captured = stand_in.next_request().await;
    assert_eq!(http_captured.request_line, EXPECTED_HTTP_PLAIN_LINE);

    let https_result = client.get(HTTPS_TARGET_URL).timeout(REQUEST_TIMEOUT).send().await;
    assert!(https_result.is_err(), "CONNECT rejected with 502 must fail the request");
    let https_captured = stand_in.next_request().await;
    assert_eq!(https_captured.request_line, EXPECTED_CONNECT_LINE);
}

// ============================== Explicit ProxyScope ==============================

#[cfg(any(feature = "default", feature = "rustls"))]
#[tokio::test]
async fn proxy_scope_http_only_routes_http_and_bypasses_https() {
    let mut proxy_stand_in = StandInServer::spawn(BAD_GATEWAY_RESPONSE).await;
    let mut direct_origin = DirectAcceptProbe::spawn().await;
    let direct_https_url = format!("https://{LOCALHOST_IP}:{}/", direct_origin.port());

    let proxy = ProxyConfig::new(ProxyType::Http, proxy_stand_in.proxy_url()).with_scope(ProxyScope::HttpOnly);
    let client = create_http_client(Some(&proxy)).expect("client builds");

    let proxied_response = client
        .get(HTTP_PROXIED_URL)
        .timeout(REQUEST_TIMEOUT)
        .send()
        .await
        .expect("HTTP request reaches HttpOnly proxy");
    assert_eq!(proxied_response.status(), StatusCode::BAD_GATEWAY);
    assert_eq!(
        proxy_stand_in.next_request().await.request_line,
        EXPECTED_HTTP_PROXIED_LINE
    );

    let direct_result = client.get(&direct_https_url).timeout(REQUEST_TIMEOUT).send().await;
    assert!(direct_result.is_err(), "raw TCP probe closes before TLS completes");
    direct_origin.wait_for_connection().await;

    let sentinel_response = client
        .get(HTTP_SENTINEL_URL)
        .timeout(REQUEST_TIMEOUT)
        .send()
        .await
        .expect("sentinel HTTP request reaches HttpOnly proxy");
    assert_eq!(sentinel_response.status(), StatusCode::BAD_GATEWAY);
    assert_eq!(
        proxy_stand_in.next_request().await.request_line,
        EXPECTED_HTTP_SENTINEL_LINE
    );
}

#[cfg(any(feature = "default", feature = "rustls"))]
#[tokio::test]
async fn proxy_scope_https_only_routes_https_and_bypasses_http() {
    let mut proxy_stand_in = StandInServer::spawn(BAD_GATEWAY_RESPONSE).await;
    let mut direct_origin = StandInServer::spawn(OK_RESPONSE).await;
    let direct_http_url = format!("http://{LOCALHOST_IP}:{}/direct", direct_origin.port());

    let proxy = ProxyConfig::new(ProxyType::Http, proxy_stand_in.proxy_url()).with_scope(ProxyScope::HttpsOnly);
    let client = create_http_client(Some(&proxy)).expect("client builds");

    let direct_response = client
        .get(&direct_http_url)
        .timeout(REQUEST_TIMEOUT)
        .send()
        .await
        .expect("HTTP request bypasses HttpsOnly proxy and hits direct origin");
    assert_eq!(direct_response.status(), StatusCode::OK);
    assert_eq!(direct_response.text().await.expect("response body"), OK_BODY);
    assert_eq!(
        direct_origin.next_request().await.request_line,
        EXPECTED_DIRECT_GET_LINE
    );

    let https_result = client.get(HTTPS_TARGET_URL).timeout(REQUEST_TIMEOUT).send().await;
    assert!(https_result.is_err(), "CONNECT rejected with 502 must fail the request");
    assert_eq!(proxy_stand_in.next_request().await.request_line, EXPECTED_CONNECT_LINE);
}

// ============================== Auth & no-proxy ==============================

#[cfg(any(feature = "default", feature = "rustls"))]
#[tokio::test]
async fn proxy_with_auth_sends_basic_proxy_authorization_on_connect() {
    let mut stand_in = StandInServer::spawn(BAD_GATEWAY_RESPONSE).await;
    let proxy = ProxyConfig::new(ProxyType::Http, stand_in.proxy_url()).with_auth(AUTH_USERNAME, AUTH_PASSWORD);
    let client = create_http_client(Some(&proxy)).expect("client builds");

    let result = client.get(HTTPS_TARGET_URL).timeout(REQUEST_TIMEOUT).send().await;
    assert!(result.is_err(), "CONNECT rejected with 502 must fail the request");

    let captured = stand_in.next_request().await;
    assert_eq!(captured.request_line, EXPECTED_CONNECT_LINE);
    assert_eq!(
        captured.header_value(PROXY_AUTHORIZATION_HEADER),
        Some(EXPECTED_PROXY_AUTH_VALUE)
    );
}

#[cfg(any(feature = "default", feature = "rustls"))]
#[tokio::test]
async fn proxy_with_no_proxy_bypasses_matching_https_host() {
    let mut stand_in = StandInServer::spawn(BAD_GATEWAY_RESPONSE).await;
    let mut direct_origin = DirectAcceptProbe::spawn().await;
    let direct_https_url = format!("https://{LOCALHOST_IP}:{}/", direct_origin.port());

    let proxy = ProxyConfig::new(ProxyType::Http, stand_in.proxy_url()).with_no_proxy(vec![LOCALHOST_IP.to_string()]);
    let client = create_http_client(Some(&proxy)).expect("client builds");

    let bypass_result = client.get(&direct_https_url).timeout(REQUEST_TIMEOUT).send().await;
    assert!(bypass_result.is_err(), "raw TCP probe closes before TLS completes");
    direct_origin.wait_for_connection().await;

    let proxied_result = client.get(PROXIED_HTTPS_URL).timeout(REQUEST_TIMEOUT).send().await;
    assert!(
        proxied_result.is_err(),
        "CONNECT rejected with 502 must fail the request"
    );

    let captured = stand_in.next_request().await;
    assert_eq!(captured.request_line, EXPECTED_PROXIED_CONNECT_LINE);
}

// ============================== Fail-closed client creation ==============================

#[test]
fn create_http_client_rejects_invalid_proxy_url() {
    let invalid_proxy = ProxyConfig::new(ProxyType::Http, INVALID_PROXY_URL);
    let result = create_http_client(Some(&invalid_proxy));
    assert_matches!(
        result,
        Err(Error::Http { context, .. }) if context == EXPECTED_INVALID_PROXY_CONTEXT
    );
}

#[test]
fn create_http_client_redacts_embedded_password_in_invalid_proxy_error() {
    let invalid_proxy = ProxyConfig::new(ProxyType::Http, "http://alice:embedded-secret@[::1");
    let result = create_http_client(Some(&invalid_proxy));
    assert_matches!(
        result,
        Err(Error::Http { url, context, .. })
            if context == EXPECTED_INVALID_PROXY_CONTEXT
                && url.contains("[REDACTED]")
                && !url.contains("embedded-secret")
    );
}
