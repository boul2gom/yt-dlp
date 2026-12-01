//! The metadata extractors run their own yt-dlp command lines, so the configured
//! proxy must reach them. A raw TCP listener stands in for the proxy: the
//! extractor's yt-dlp process should open a CONNECT to YouTube through it.

use std::path::PathBuf;
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
use tokio::time;
use yt_dlp::Downloader;
use yt_dlp::client::Libraries;
use yt_dlp::client::proxy::{ProxyConfig, ProxyType};

/// Budget for the whole metadata fetch; the stand-in rejects it, so it ends early.
const FETCH_TIMEOUT: Duration = Duration::from_secs(20);
/// Video whose metadata fetch the extractor starts.
const VIDEO_URL: &str = "https://www.youtube.com/watch?v=aqz-KE-bpKQ";
/// Host the extractor must open a tunnel to.
const EXPECTED_HOST: &str = "youtube.com";
/// Response that makes the stand-in reject the tunnel.
const REJECT_RESPONSE: &[u8] = b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";

/// Reads the HTTP request line and drains remaining request headers before replying 502.
async fn handle_proxy_connection(socket: TcpStream, line_tx: oneshot::Sender<String>) {
    let mut reader = BufReader::new(socket);
    let mut first = String::new();
    let _ = reader.read_line(&mut first).await;

    let mut header = String::new();
    while reader.read_line(&mut header).await.unwrap_or(0) > 0 {
        let is_blank = header == "\r\n" || header == "\n";
        header.clear();
        if is_blank {
            break;
        }
    }

    let _ = line_tx.send(first.trim_end().to_owned());
    let stream = reader.get_mut();
    let _ = stream.write_all(REJECT_RESPONSE).await;
    let _ = stream.shutdown().await;
}

#[tokio::test]
#[ignore = "requires yt-dlp binary on PATH"]
async fn extractor_metadata_fetch_goes_through_the_proxy() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind proxy stand-in");
    let addr = listener.local_addr().expect("local addr");
    let (line_tx, line_rx) = oneshot::channel::<String>();
    let server = tokio::spawn(async move {
        if let Ok((socket, _)) = listener.accept().await {
            handle_proxy_connection(socket, line_tx).await;
        }
    });

    let scratch = tempfile::tempdir().expect("scratch dir");
    let libraries = Libraries::new(PathBuf::from("yt-dlp"), PathBuf::from("ffmpeg"));
    let downloader = Downloader::builder(libraries, scratch.path())
        .with_proxy(ProxyConfig::new(ProxyType::Http, format!("http://{addr}")))
        .build()
        .await
        .expect("downloader builds");

    let fetch_result = time::timeout(FETCH_TIMEOUT, downloader.fetch_video_infos(VIDEO_URL)).await;
    server.abort();
    let _ = server.await;

    assert!(
        matches!(fetch_result, Ok(Err(_))),
        "expected metadata fetch to fail with proxy 502 before timeout, got: {fetch_result:?}"
    );

    let first = line_rx
        .await
        .expect("the extractor's yt-dlp should have contacted the proxy");
    assert!(first.starts_with("CONNECT "), "{first}");
    assert!(first.contains(EXPECTED_HOST), "{first}");
}
