use wiremock::matchers::{method, path, path_regex};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

use super::fixtures;

/// Sets up a minimal wiremock server serving HLS master + media playlists and segments.
///
/// Mounts three routes:
/// - `GET /hls/master.m3u8` — HLS master playlist
/// - `GET /hls/*.m3u8` — HLS media playlist
/// - `GET /hls/segment_N.ts` — TS segment bytes
pub async fn setup_hls_server() -> MockServer {
    let server = MockServer::start().await;

    let master_content = fixtures::load_hls_fixture("master.m3u8", &server.uri());
    Mock::given(method("GET"))
        .and(path("/hls/master.m3u8"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_string(master_content)
                .insert_header("Content-Type", "application/vnd.apple.mpegurl"),
        )
        .mount(&server)
        .await;

    let media_content = fixtures::load_hls_fixture("media.m3u8", &server.uri());
    Mock::given(method("GET"))
        .and(path_regex(r"^/hls/.*\.m3u8$"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_string(media_content)
                .insert_header("Content-Type", "application/vnd.apple.mpegurl"),
        )
        .mount(&server)
        .await;

    let segment_bytes = fixtures::load_media_bytes("small.ts");
    Mock::given(method("GET"))
        .and(path_regex(r"^/hls/segment_\d+\.ts$"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_bytes(segment_bytes)
                .insert_header("Content-Type", "video/mp2t"),
        )
        .mount(&server)
        .await;

    server
}

/// Answers with `body`, or with the requested part of it, like a real file server.
pub fn serve_ranges(body: Vec<u8>) -> impl Fn(&Request) -> ResponseTemplate {
    move |request| {
        let range = request
            .headers
            .get("range")
            .and_then(|value| value.to_str().ok()?.strip_prefix("bytes=")?.split_once('-'));
        let Some((start, end)) = range else {
            return ResponseTemplate::new(200).set_body_bytes(body.clone());
        };

        let start: usize = start.parse().expect("invalid range start");
        let end = end.parse().unwrap_or(usize::MAX).min(body.len().saturating_sub(1));
        if start > end {
            return ResponseTemplate::new(416);
        }
        ResponseTemplate::new(206)
            .insert_header("Content-Range", format!("bytes {start}-{end}/{}", body.len()))
            .set_body_bytes(&body[start..=end])
    }
}

/// Sets up a mock HTTP server that serves media files, HLS playlists, and thumbnails.
pub async fn setup_media_server() -> MockServer {
    let server = MockServer::start().await;
    let media_bytes = fixtures::load_media_bytes("small.bin");

    // Serve a generic media file for all /media/* requests
    Mock::given(method("GET"))
        .and(path_regex(r"^/media/.*"))
        .respond_with(serve_ranges(media_bytes.clone()))
        .mount(&server)
        .await;

    // Serve thumbnail images
    Mock::given(method("GET"))
        .and(path_regex(r"^/thumbnails/.*"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_bytes(vec![0xFF, 0xD8, 0xFF, 0xE0]) // minimal JPEG header
                .insert_header("Content-Type", "image/jpeg"),
        )
        .mount(&server)
        .await;

    // Serve storyboard images
    Mock::given(method("GET"))
        .and(path_regex(r"^/storyboard/.*"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_bytes(vec![0xFF, 0xD8, 0xFF, 0xE0])
                .insert_header("Content-Type", "image/jpeg"),
        )
        .mount(&server)
        .await;

    // Serve HLS master playlist
    Mock::given(method("GET"))
        .and(path("/hls/master.m3u8"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_string(fixtures::load_hls_fixture("master.m3u8", &server.uri()))
                .insert_header("Content-Type", "application/vnd.apple.mpegurl"),
        )
        .mount(&server)
        .await;

    // Serve HLS media playlist
    Mock::given(method("GET"))
        .and(path_regex(r"^/hls/.*\.m3u8$"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_string(fixtures::load_hls_fixture("media.m3u8", &server.uri()))
                .insert_header("Content-Type", "application/vnd.apple.mpegurl"),
        )
        .mount(&server)
        .await;

    // Serve HLS segments
    Mock::given(method("GET"))
        .and(path_regex(r"^/hls/segment_\d+\.ts$"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_bytes(media_bytes)
                .insert_header("Content-Type", "video/mp2t"),
        )
        .mount(&server)
        .await;

    // Serve SRT subtitle files (under /captions/ and /subtitles/)
    Mock::given(method("GET"))
        .and(path_regex(r"^/(captions|subtitles)/.*\.srt$"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_string(fixtures::load_subtitle_string("sample.srt"))
                .insert_header("Content-Type", "text/plain; charset=utf-8"),
        )
        .mount(&server)
        .await;

    // Serve VTT subtitle files (under /captions/ and /subtitles/)
    Mock::given(method("GET"))
        .and(path_regex(r"^/(captions|subtitles)/.*\.vtt$"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_string(fixtures::load_subtitle_string("sample.vtt"))
                .insert_header("Content-Type", "text/vtt; charset=utf-8"),
        )
        .mount(&server)
        .await;

    // Serve JSON captions (live chat etc.)
    Mock::given(method("GET"))
        .and(path_regex(r"^/(captions|subtitles)/.*\.json[3]?$"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_string("{\"events\":[]}")
                .insert_header("Content-Type", "application/json"),
        )
        .mount(&server)
        .await;

    // Serve other caption formats (srv1, srv2, srv3, ttml, ass, ssa)
    Mock::given(method("GET"))
        .and(path_regex(r"^/(captions|subtitles)/.*\.(srv[123]|ttml|ass|ssa)$"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_string("")
                .insert_header("Content-Type", "text/plain; charset=utf-8"),
        )
        .mount(&server)
        .await;

    server
}
