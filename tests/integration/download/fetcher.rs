use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};
use yt_dlp::download::Fetcher;
use yt_dlp::error::Error;

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

async fn setup_json_server() -> MockServer {
    let server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/data.json"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(serde_json::json!({"key": "value", "count": 42}))
                .insert_header("Content-Type", "application/json"),
        )
        .mount(&server)
        .await;

    server
}

async fn setup_binary_server() -> MockServer {
    let server = MockServer::start().await;
    let body = vec![0xFE; 8192]; // 8KB

    Mock::given(method("GET"))
        .and(path("/asset.bin"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_bytes(body)
                .insert_header("Content-Type", "application/octet-stream")
                .insert_header("Content-Length", "8192")
                .insert_header("Accept-Ranges", "bytes"),
        )
        .mount(&server)
        .await;

    server
}

async fn setup_no_range_server() -> MockServer {
    let server = MockServer::start().await;
    let body = vec![0xAB; 2048];

    Mock::given(method("GET"))
        .and(path("/simple.bin"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_bytes(body)
                .insert_header("Content-Type", "application/octet-stream"),
        )
        .mount(&server)
        .await;

    server
}

// ---------------------------------------------------------------------------
// fetch_json
// ---------------------------------------------------------------------------

#[tokio::test]
async fn fetch_json_success() {
    let server = setup_json_server().await;
    let client = Arc::new(reqwest::Client::new());

    let fetcher = Fetcher::with_client(format!("{}/data.json", server.uri()), client);

    let json: serde_json::Value = fetcher.fetch_json(None).await.expect("fetch_json failed");
    assert_eq!(json["key"], "value");
    assert_eq!(json["count"], 42);
}

// ---------------------------------------------------------------------------
// fetch_text
// ---------------------------------------------------------------------------

#[tokio::test]
async fn fetch_text_success() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/hello.txt"))
        .respond_with(ResponseTemplate::new(200).set_body_string("Hello, World!"))
        .mount(&server)
        .await;

    let client = Arc::new(reqwest::Client::new());
    let fetcher = Fetcher::with_client(format!("{}/hello.txt", server.uri()), client);

    let text: String = fetcher.fetch_text(None).await.expect("fetch_text failed");
    assert_eq!(text, "Hello, World!");
}

// ---------------------------------------------------------------------------
// fetch_asset — file download
// ---------------------------------------------------------------------------

#[tokio::test]
async fn fetch_asset_downloads_file() {
    let server = setup_binary_server().await;
    let dir = tempfile::tempdir().expect("tempdir failed");
    let dest = dir.path().join("downloaded.bin");

    let client = Arc::new(reqwest::Client::new());
    let fetcher = Fetcher::with_client(format!("{}/asset.bin", server.uri()), client)
        .with_parallel_segments(1)
        .with_retry_attempts(1);

    let _: () = fetcher.fetch_asset(&dest).await.expect("fetch_asset failed");

    assert!(dest.exists(), "file should exist");
    let content = std::fs::read(&dest).unwrap();
    assert!(
        !content.is_empty(),
        "downloaded file should not be empty (size={})",
        content.len()
    );
}

// ---------------------------------------------------------------------------
// fetch_asset without range support (simple fallback)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn fetch_asset_simple_fallback() {
    let server = setup_no_range_server().await;
    let dir = tempfile::tempdir().expect("tempdir failed");
    let dest = dir.path().join("simple.bin");

    let client = Arc::new(reqwest::Client::new());
    let fetcher = Fetcher::with_client(format!("{}/simple.bin", server.uri()), client);

    let _: () = fetcher.fetch_asset(&dest).await.expect("fetch_asset failed");

    assert!(dest.exists());
    let content = std::fs::read(&dest).unwrap();
    assert_eq!(content.len(), 2048, "expected 2048 bytes, got {}", content.len());
}

// ---------------------------------------------------------------------------
// Builder pattern
// ---------------------------------------------------------------------------

#[tokio::test]
async fn builder_chain() {
    let client = Arc::new(reqwest::Client::new());

    let fetcher = Fetcher::with_client("https://example.com/file", client)
        .with_speed_profile(yt_dlp::download::SpeedProfile::Aggressive)
        .with_parallel_segments(8)
        .with_retry_attempts(5);

    let debug = format!("{fetcher:?}");
    assert!(debug.contains("parallel_segments: 8"), "{debug}");
    assert!(debug.contains("segment_size: 10485760"), "the profile sets it: {debug}");
}

// ---------------------------------------------------------------------------
// Display / Debug
// ---------------------------------------------------------------------------

#[tokio::test]
async fn display_and_debug() {
    let client = Arc::new(reqwest::Client::new());
    let fetcher = Fetcher::with_client("https://example.com", client);

    let display = format!("{fetcher}");
    let debug = format!("{fetcher:?}");
    assert!(!display.is_empty());
    assert!(!debug.is_empty());
}

// ---------------------------------------------------------------------------
// fetch_json with 404 returns error
// ---------------------------------------------------------------------------

#[tokio::test]
async fn fetch_json_404_returns_error() {
    let server = MockServer::start().await;
    // No routes mounted — all requests get 404

    let client = Arc::new(reqwest::Client::new());
    let fetcher = Fetcher::with_client(format!("{}/nonexistent.json", server.uri()), client);

    let result: yt_dlp::error::Result<serde_json::Value> = fetcher.fetch_json(None).await;
    assert!(result.is_err());
}

// ---------------------------------------------------------------------------
// Retry on failure
// ---------------------------------------------------------------------------

#[tokio::test]
async fn fetch_retries_on_server_error() {
    let server = MockServer::start().await;

    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(503))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"ok": true})))
        .mount(&server)
        .await;

    let fetcher = Fetcher::with_client(server.uri(), Arc::new(reqwest::Client::new()));

    assert_eq!(fetcher.fetch_json(None).await.expect("retry failed")["ok"], true);
    assert_eq!(server.received_requests().await.unwrap().len(), 2);
}

#[tokio::test]
async fn fetch_asset_honors_retry_attempts() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(503))
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();

    for attempts in [1, 2] {
        server.reset().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(503))
            .mount(&server)
            .await;
        let fetcher =
            Fetcher::with_client(server.uri(), Arc::new(reqwest::Client::new())).with_retry_attempts(attempts);

        let error = fetcher.fetch_asset(dir.path().join("file")).await.unwrap_err();

        assert!(
            matches!(error, Error::UnexpectedStatus { status: 503, .. }),
            "{error:?}"
        );
        assert_eq!(server.received_requests().await.unwrap().len(), attempts);
    }
}

#[tokio::test]
async fn fetch_asset_does_not_retry_a_missing_file() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();

    let fetcher = Fetcher::with_client(server.uri(), Arc::new(reqwest::Client::new()));
    let error = fetcher.fetch_asset(dir.path().join("file")).await.unwrap_err();

    assert!(
        matches!(error, Error::UnexpectedStatus { status: 404, .. }),
        "{error:?}"
    );
    assert_eq!(server.received_requests().await.unwrap().len(), 1);
}

#[tokio::test]
async fn fetch_asset_rejects_segments_that_ignore_the_range() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(|request: &Request| {
            if request.headers["range"] == "bytes=0-0" {
                let total = format!("bytes 0-0/{REMOTE_LEN}");
                return ResponseTemplate::new(206)
                    .insert_header("Content-Range", total)
                    .set_body_bytes([1]);
            }
            ResponseTemplate::new(200).set_body_bytes(remote_body())
        })
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();

    let result = Fetcher::with_client(server.uri(), Arc::new(reqwest::Client::new()))
        .with_segment_size(SEGMENT)
        .fetch_asset(dir.path().join("file"))
        .await;

    assert!(result.is_err(), "the file would be corrupted");
}

/// Serves `REMOTE_LEN` bytes, but cuts the first `drops` segment responses in the middle.
async fn start_unstable_server(drops: usize) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let remaining = Arc::new(AtomicUsize::new(drops));
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let remaining = Arc::clone(&remaining);
            tokio::spawn(async move {
                let mut buffer = [0u8; 4096];
                let read = socket.read(&mut buffer).await.unwrap_or(0);
                let request = String::from_utf8_lossy(&buffer[..read]).to_lowercase();
                let Some(range) = request.split("bytes=").nth(1) else {
                    return;
                };
                let (start, end) = range.split("\r\n").next().unwrap().split_once('-').unwrap();
                let (start, end): (usize, usize) = (start.parse().unwrap(), end.parse().unwrap());
                let body = &remote_body()[start..=end];
                let head = format!(
                    "HTTP/1.1 206 Partial Content\r\nConnection: close\r\nContent-Length: {}\r\nContent-Range: bytes {start}-{end}/{REMOTE_LEN}\r\n\r\n",
                    body.len()
                );
                let is_cut = end > 0
                    && remaining
                        .try_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
                        .is_ok();
                let sent = if is_cut { body.len() / 2 } else { body.len() };
                let _ = socket.write_all(head.as_bytes()).await;
                let _ = socket.write_all(&body[..sent]).await;
                let _ = socket.shutdown().await;
            });
        }
    });
    url
}

#[tokio::test]
async fn fetch_asset_retries_a_connection_cut_in_the_middle_of_a_segment() {
    let url = start_unstable_server(2).await;
    let dir = tempfile::tempdir().unwrap();
    let destination = dir.path().join("file");

    Fetcher::with_client(url, Arc::new(reqwest::Client::new()))
        .with_segment_size(REMOTE_LEN)
        .fetch_asset(&destination)
        .await
        .expect("the segment should be retried");

    assert_eq!(std::fs::read(&destination).unwrap(), remote_body());
}

// ---------------------------------------------------------------------------
// With range constraint
// ---------------------------------------------------------------------------

#[tokio::test]
async fn with_range_downloads_only_these_bytes() {
    let remote = RangeServer::start(&[]).await;
    let dir = tempfile::tempdir().unwrap();
    let destination = dir.path().join("clip");

    Fetcher::with_client(remote.server.uri(), Arc::new(reqwest::Client::new()))
        .with_segment_size(SEGMENT)
        .with_range(500, 2099)
        .fetch_asset(&destination)
        .await
        .expect("download failed");

    assert_eq!(std::fs::read(&destination).unwrap(), remote_body()[500..=2099]);
}

// ---------------------------------------------------------------------------
// Existing files and interrupted downloads
// ---------------------------------------------------------------------------

const SEGMENT: usize = 1000;
const REMOTE_LEN: usize = 5 * SEGMENT;

/// Serves `REMOTE_LEN` bytes with range support, and rejects the segments listed in `broken`.
struct RangeServer {
    server: MockServer,
    broken: Arc<Mutex<Vec<usize>>>,
}

impl RangeServer {
    async fn start(broken: &[usize]) -> Self {
        let server = MockServer::start().await;
        let broken = Arc::new(Mutex::new(broken.to_vec()));
        let rejected = Arc::clone(&broken);
        Mock::given(method("GET"))
            .respond_with(move |request: &Request| {
                let range = request.headers["range"].to_str().unwrap().trim_start_matches("bytes=");
                let (start, end) = range.split_once('-').unwrap();
                let start: usize = start.parse().unwrap();
                let end: usize = end.parse().unwrap();
                if end > 0 && rejected.lock().unwrap().contains(&(start / SEGMENT)) {
                    return ResponseTemplate::new(403);
                }
                ResponseTemplate::new(206)
                    .insert_header("Content-Range", format!("bytes {start}-{end}/{REMOTE_LEN}"))
                    .set_body_bytes(remote_body()[start..=end].to_vec())
            })
            .mount(&server)
            .await;

        Self { server, broken }
    }

    async fn download(&self, destination: &Path) -> yt_dlp::error::Result<()> {
        Fetcher::with_client(self.server.uri(), Arc::new(reqwest::Client::new()))
            .with_segment_size(SEGMENT)
            .fetch_asset(destination)
            .await
    }

    /// Number of requests received so far, without the range probes.
    async fn segment_requests(&self) -> usize {
        let requests = self.server.received_requests().await.unwrap();
        requests.iter().filter(|r| r.headers["range"] != "bytes=0-0").count()
    }
}

fn remote_body() -> Vec<u8> {
    (0..REMOTE_LEN).map(|i| (i % 251) as u8 + 1).collect()
}

#[tokio::test]
async fn fetch_asset_replaces_an_unrelated_existing_file() {
    let remote = RangeServer::start(&[]).await;
    let dir = tempfile::tempdir().unwrap();
    let destination = dir.path().join("video.mp4");
    std::fs::write(&destination, vec![0xFF; REMOTE_LEN - 500]).unwrap();

    remote.download(&destination).await.expect("download failed");

    assert_eq!(std::fs::read(&destination).unwrap(), remote_body());
}

#[tokio::test]
async fn fetch_asset_resumes_a_failed_download() {
    // The last segment, so that all the others are done or in progress when it fails
    let remote = RangeServer::start(&[4]).await;
    let dir = tempfile::tempdir().unwrap();
    let destination = dir.path().join("video.mp4");
    let parts = dir.path().join("video.mp4.parts");

    assert!(remote.download(&destination).await.is_err());
    assert!(parts.exists(), "an unfinished download must stay marked as such");
    let before = remote.segment_requests().await;

    remote.broken.lock().unwrap().clear();
    remote.download(&destination).await.expect("resume failed");

    assert_eq!(std::fs::read(&destination).unwrap(), remote_body());
    assert_eq!(
        remote.segment_requests().await - before,
        1,
        "only the missing segment is fetched"
    );
    assert!(!parts.exists());
}

#[tokio::test]
async fn fetch_asset_restarts_when_progress_belongs_to_another_layout() {
    let remote = RangeServer::start(&[]).await;
    let dir = tempfile::tempdir().unwrap();
    let destination = dir.path().join("video.mp4");
    std::fs::write(&destination, vec![0xFF; REMOTE_LEN]).unwrap();
    // Format used up to 2.11.2: segment indices only
    std::fs::write(dir.path().join("video.mp4.parts"), "0\n1\n2\n").unwrap();

    remote.download(&destination).await.expect("download failed");

    assert_eq!(std::fs::read(&destination).unwrap(), remote_body());
}

#[tokio::test]
async fn fetch_asset_skips_a_complete_file() {
    let remote = RangeServer::start(&[]).await;
    let dir = tempfile::tempdir().unwrap();
    let destination = dir.path().join("video.mp4");

    remote.download(&destination).await.expect("download failed");
    let before = remote.segment_requests().await;
    remote.download(&destination).await.expect("second download failed");

    assert_eq!(remote.segment_requests().await, before);
}

#[tokio::test]
async fn fetch_asset_without_range_support_replaces_the_existing_file() {
    let server = setup_no_range_server().await;
    let dir = tempfile::tempdir().unwrap();
    let destination = dir.path().join("video.mp4");
    let url = format!("{}/simple.bin", server.uri());
    let fetcher = Fetcher::with_client(url, Arc::new(reqwest::Client::new()));

    fetcher.fetch_asset(&destination).await.expect("first download failed");
    let expected = std::fs::read(&destination).unwrap();
    std::fs::write(&destination, b"something else").unwrap();
    fetcher.fetch_asset(&destination).await.expect("second download failed");

    assert_eq!(std::fs::read(&destination).unwrap(), expected);
}

// ---------------------------------------------------------------------------
// Misleading servers and stale tracking files
// ---------------------------------------------------------------------------

/// Fetches `url` to `destination` with small segments and a single attempt, and fails instead of hanging.
async fn fetch_once(url: String, destination: &std::path::Path) -> yt_dlp::error::Result<()> {
    let fetcher = Fetcher::with_client(url, Arc::new(reqwest::Client::new()))
        .with_segment_size(SEGMENT)
        .with_retry_attempts(1);
    tokio::time::timeout(Duration::from_secs(5), fetcher.fetch_asset(destination))
        .await
        .expect("the download must end")
}

#[tokio::test]
async fn fetch_asset_rejects_segments_of_the_wrong_length() {
    for served in [SEGMENT / 2, SEGMENT * 2] {
        let server = MockServer::start().await;
        let response = ResponseTemplate::new(206)
            .insert_header("Content-Range", format!("bytes 0-0/{REMOTE_LEN}"))
            .set_body_bytes(vec![1; served]);
        Mock::given(method("GET")).respond_with(response).mount(&server).await;
        let dir = tempfile::tempdir().unwrap();

        let result = fetch_once(server.uri(), &dir.path().join("file")).await;

        assert!(result.is_err(), "{served} bytes per segment were accepted");
    }
}

#[tokio::test]
async fn fetch_asset_downloads_a_file_of_unknown_size() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(|request: &Request| match request.headers.get("range") {
            Some(_) => ResponseTemplate::new(206)
                .insert_header("Content-Range", "bytes 0-0/*")
                .set_body_bytes([1]),
            None => ResponseTemplate::new(200).set_body_bytes(remote_body()),
        })
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let destination = dir.path().join("file");

    fetch_once(server.uri(), &destination).await.expect("fetch failed");

    assert_eq!(std::fs::read(&destination).unwrap(), remote_body());
}

#[tokio::test]
async fn fetch_asset_ends_when_every_segment_was_already_downloaded() {
    let url = start_unstable_server(0).await;
    let dir = tempfile::tempdir().unwrap();
    let destination = dir.path().join("file");
    std::fs::write(&destination, remote_body()).unwrap();
    let segments: String = (0..REMOTE_LEN.div_ceil(SEGMENT)).map(|i| format!("{i}\n")).collect();
    let parts = dir.path().join("file.parts");
    std::fs::write(&parts, format!("{REMOTE_LEN} {SEGMENT} 0\n{segments}")).unwrap();

    fetch_once(url, &destination).await.expect("fetch failed");

    assert_eq!(std::fs::read(&destination).unwrap(), remote_body());
    assert!(!parts.exists());
}

#[tokio::test]
async fn fetch_asset_does_not_resume_into_another_file() {
    let url = start_unstable_server(0).await;
    let dir = tempfile::tempdir().unwrap();
    let destination = dir.path().join("file");
    std::fs::write(&destination, b"something else").unwrap();
    std::fs::write(
        dir.path().join("file.parts"),
        format!("{REMOTE_LEN} {SEGMENT} 0\n0\n1\n"),
    )
    .unwrap();

    fetch_once(url, &destination).await.expect("fetch failed");

    assert_eq!(std::fs::read(&destination).unwrap(), remote_body());
}

#[tokio::test]
async fn empty_byte_range_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let fetcher = Fetcher::with_client("http://127.0.0.1:1", Arc::new(reqwest::Client::new())).with_range(10, 9);
    let result = fetcher.fetch_asset(dir.path().join("file")).await;
    assert!(
        matches!(result, Err(Error::InvalidPartialRange { .. })),
        "got {result:?}"
    );
}
