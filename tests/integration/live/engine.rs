//! Behaviour of the live engine on imperfect streams.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use tokio_stream::StreamExt;
use tokio_util::sync::CancellationToken;
use wiremock::matchers::path;
use wiremock::{Mock, MockServer, Request, ResponseTemplate};
use yt_dlp::error::Result;
use yt_dlp::events::EventBus;
use yt_dlp::live::{LiveFragmentStreamer, LiveRecorder, LiveStreamConfig, RecordingConfig, RecordingResult};

/// Longest time a test may take before it is considered stuck.
const DEADLINE: Duration = Duration::from_secs(20);

/// Serves `playlists` one after the other, then the last one forever. Any other path answers its
/// own name between brackets, except the ones containing `missing`.
async fn serve(playlists: Vec<String>) -> MockServer {
    let server = MockServer::start().await;
    let last = playlists.len() - 1;
    for (i, playlist) in playlists.into_iter().enumerate() {
        let mock = Mock::given(path("/live.m3u8")).respond_with(ResponseTemplate::new(200).set_body_string(playlist));
        let mock = if i < last { mock.up_to_n_times(1) } else { mock };
        mock.mount(&server).await;
    }
    Mock::given(wiremock::matchers::any())
        .respond_with(|request: &Request| {
            let name = request.url.path().trim_start_matches('/');
            if name.contains("missing") {
                return ResponseTemplate::new(404);
            }
            ResponseTemplate::new(200).set_body_string(format!("[{name}]"))
        })
        .mount(&server)
        .await;
    server
}

/// Builds a playlist whose first segment has the number `sequence`.
fn playlist(sequence: u64, segments: &[&str], tail: &str) -> String {
    let segments: String = segments.iter().map(|name| format!("#EXTINF:1.0,\n{name}\n")).collect();
    format!("#EXTM3U\n#EXT-X-TARGETDURATION:1\n#EXT-X-MEDIA-SEQUENCE:{sequence}\n{segments}{tail}")
}

const END: &str = "#EXT-X-ENDLIST\n";

struct Recording {
    output: PathBuf,
    token: CancellationToken,
    bus: EventBus,
    max_duration: Option<Duration>,
}

impl Recording {
    fn new(dir: &Path) -> Self {
        Self {
            output: dir.join("live.ts"),
            token: CancellationToken::new(),
            bus: EventBus::with_default_capacity(),
            max_duration: None,
        }
    }

    async fn run(&self, url: String) -> Result<RecordingResult> {
        let config = RecordingConfig {
            stream_url: url,
            output_path: self.output.clone(),
            video_id: "id".to_string(),
            quality: "720p".to_string(),
            max_duration: self.max_duration,
            cancellation_token: self.token.clone(),
            event_bus: self.bus.clone(),
        };
        let recorder = LiveRecorder::new(config, Arc::new(reqwest::Client::new()));
        tokio::time::timeout(DEADLINE, recorder.record())
            .await
            .expect("the recording must end")
    }

    fn content(&self) -> String {
        std::fs::read_to_string(&self.output).expect("no output file")
    }
}

fn live_url(server: &MockServer) -> String {
    format!("{}/live.m3u8", server.uri())
}

#[tokio::test]
async fn overlapping_playlists_record_each_segment_once() {
    let server = serve(vec![
        playlist(0, &["0", "1"], ""),
        playlist(1, &["1", "2"], ""),
        playlist(2, &["2", "3"], END),
    ])
    .await;
    let dir = tempfile::tempdir().unwrap();
    let recording = Recording::new(dir.path());

    let result = recording.run(live_url(&server)).await.expect("recording failed");

    assert_eq!(recording.content(), "[0][1][2][3]");
    assert_eq!(result.segments_downloaded, 4);
    assert_eq!(result.total_bytes, 12);
}

#[tokio::test]
async fn long_playlists_are_recorded_once() {
    let names: Vec<String> = (0..600).map(|i| i.to_string()).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let server = serve(vec![playlist(0, &names, ""), playlist(0, &names, END)]).await;
    let dir = tempfile::tempdir().unwrap();

    let result = Recording::new(dir.path())
        .run(live_url(&server))
        .await
        .expect("recording failed");

    assert_eq!(result.segments_downloaded, 600);
}

#[tokio::test]
async fn missing_segment_is_skipped() {
    let server = serve(vec![playlist(0, &["0", "missing", "2"], END)]).await;
    let dir = tempfile::tempdir().unwrap();
    let recording = Recording::new(dir.path());

    recording.run(live_url(&server)).await.expect("recording failed");

    assert_eq!(recording.content(), "[0][2]");
}

#[tokio::test]
async fn restarted_numbering_is_followed() {
    let server = serve(vec![playlist(1000, &["old"], ""), playlist(0, &["new"], END)]).await;
    let dir = tempfile::tempdir().unwrap();
    let recording = Recording::new(dir.path());

    recording.run(live_url(&server)).await.expect("recording failed");

    assert_eq!(recording.content(), "[old][new]");
}

#[tokio::test]
async fn initialization_section_is_written_when_it_changes() {
    let segments = "#EXTM3U\n#EXT-X-TARGETDURATION:1\n\
        #EXT-X-MAP:URI=\"init-a\"\n#EXTINF:1.0,\n0\n#EXTINF:1.0,\n1\n\
        #EXT-X-MAP:URI=\"init-b\"\n#EXTINF:1.0,\n2\n#EXT-X-ENDLIST\n";
    let server = serve(vec![segments.to_string()]).await;
    let dir = tempfile::tempdir().unwrap();
    let recording = Recording::new(dir.path());

    recording.run(live_url(&server)).await.expect("recording failed");

    assert_eq!(recording.content(), "[init-a][0][1][init-b][2]");
}

#[tokio::test]
async fn encrypted_stream_is_refused() {
    let encrypted = "#EXTM3U\n#EXT-X-TARGETDURATION:1\n\
        #EXT-X-KEY:METHOD=AES-128,URI=\"key\"\n#EXTINF:1.0,\n0\n#EXT-X-ENDLIST\n";
    let server = serve(vec![encrypted.to_string()]).await;
    let dir = tempfile::tempdir().unwrap();
    let recording = Recording::new(dir.path());
    let mut events = recording.bus.subscribe();

    let error = recording.run(live_url(&server)).await.unwrap_err();

    assert!(error.to_string().contains("Fallback"), "{error}");
    let mut types = Vec::new();
    while let Ok(event) = events.try_recv() {
        types.push(event.event_type());
    }
    assert_eq!(types, ["live_recording_started", "live_recording_failed"]);
}

#[tokio::test]
async fn http_error_on_the_playlist_is_reported() {
    let server = serve(vec![playlist(0, &["0"], END)]).await;
    let dir = tempfile::tempdir().unwrap();

    let result = Recording::new(dir.path())
        .run(format!("{}/missing.m3u8", server.uri()))
        .await;

    assert!(result.is_err());
}

/// Serves a playlist whose segments never arrive.
async fn serve_stalled() -> MockServer {
    let server = MockServer::start().await;
    Mock::given(path("/live.m3u8"))
        .respond_with(ResponseTemplate::new(200).set_body_string(playlist(0, &["0"], "")))
        .mount(&server)
        .await;
    Mock::given(path("/0"))
        .respond_with(ResponseTemplate::new(200).set_delay(Duration::from_secs(60)))
        .mount(&server)
        .await;
    server
}

#[tokio::test]
async fn stalled_server_does_not_prevent_cancelling() {
    let server = serve_stalled().await;
    let dir = tempfile::tempdir().unwrap();
    let recording = Recording::new(dir.path());
    let token = recording.token.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(200)).await;
        token.cancel();
    });

    let result = recording.run(live_url(&server)).await.expect("recording failed");

    assert_eq!(result.segments_downloaded, 0);
}

#[tokio::test]
async fn stalled_server_does_not_prevent_the_duration_limit() {
    let server = serve_stalled().await;
    let dir = tempfile::tempdir().unwrap();
    let mut recording = Recording::new(dir.path());
    recording.max_duration = Some(Duration::from_millis(300));

    let result = recording.run(live_url(&server)).await.expect("recording failed");

    assert!(result.total_duration < Duration::from_secs(5));
}

/// The playlist of a live stream starts with what was already broadcast.
#[tokio::test]
async fn duration_limit_counts_the_media_and_not_the_time_spent() {
    let names = ["0", "1", "2", "3", "4", "5", "6", "7"];
    let server = serve(vec![playlist(0, &names, "")]).await;
    let dir = tempfile::tempdir().unwrap();
    let mut recording = Recording::new(dir.path());
    recording.max_duration = Some(Duration::from_secs(3));

    let result = recording.run(live_url(&server)).await.expect("recording failed");

    assert_eq!(recording.content(), "[0][1][2]");
    assert_eq!(result.total_duration, Duration::from_secs(3));
}

#[tokio::test]
async fn playlist_without_target_duration_is_not_polled_in_a_loop() {
    let without_target = "#EXTM3U\n#EXTINF:1.0,\n0\n".to_string();
    let server = serve(vec![without_target]).await;
    let dir = tempfile::tempdir().unwrap();
    let mut recording = Recording::new(dir.path());
    recording.max_duration = Some(Duration::from_millis(1500));

    recording.run(live_url(&server)).await.expect("recording failed");

    let requests = server.received_requests().await.unwrap().len();
    assert!(requests <= 4, "{requests} requests in 1.5 s");
}

#[tokio::test]
async fn dropping_a_stream_stops_it_without_cancelling_the_caller_token() {
    let names: Vec<String> = (0..200).map(|i| i.to_string()).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let server = serve(vec![playlist(0, &names, "")]).await;
    let token = CancellationToken::new();
    let bus = EventBus::with_default_capacity();
    let mut events = bus.subscribe();
    let config = LiveStreamConfig {
        stream_url: live_url(&server),
        video_id: "id".to_string(),
        quality: "720p".to_string(),
        max_duration: None,
        cancellation_token: token.clone(),
        event_bus: bus,
    };

    let mut stream = LiveFragmentStreamer::new(config, Arc::new(reqwest::Client::new()))
        .stream()
        .await
        .expect("stream failed");
    let first = stream.next().await.unwrap().expect("fragment failed");
    assert_eq!(first.data, b"[0]");
    drop(stream);

    let stopped = async { while events.recv().await.unwrap().event_type() != "live_stream_stopped" {} };
    tokio::time::timeout(DEADLINE, stopped)
        .await
        .expect("the stream must stop");
    assert!(!token.is_cancelled());
}
