use std::time::Duration;

use crate::common::fixtures;
use crate::helpers;

/// Live recording on a non-live video should fail with an appropriate error.
#[tokio::test]
async fn record_live_rejects_non_live_video() {
    let server = helpers::setup_e2e_server().await;
    let tmp = fixtures::temp_test_dir();
    let downloader = helpers::build_e2e_downloader(&server.uri(), tmp.path()).await;
    let video = helpers::load_e2e_video(&server.uri());

    // video.json has is_live=false
    let result = downloader
        .record_live(&video, tmp.path().join("live_output.ts"))
        .with_max_duration(Duration::from_secs(2))
        .execute()
        .await;

    assert!(result.is_err(), "record_live should fail on non-live video");
}

/// Live recording with a live video fixture and wiremock-served HLS.
/// The native recorder fetches HLS playlists from wiremock and downloads segments.
#[tokio::test]
async fn record_live_with_hls_fixture() {
    let server = helpers::setup_e2e_server().await;
    let tmp = fixtures::temp_test_dir();
    let downloader = helpers::build_e2e_downloader(&server.uri(), tmp.path()).await;
    let video = helpers::load_e2e_live_video(&server.uri());

    let result = downloader
        .record_live(&video, tmp.path().join("hls_recording.ts"))
        .with_max_duration(Duration::from_secs(30))
        .execute()
        .await;

    let recording = result.expect("recording failed");
    assert_eq!(recording.segments_downloaded, 3);
    let segment = fixtures::load_media_bytes("small.bin");
    assert!(std::fs::read(&recording.output_path).unwrap() == segment.repeat(3));
}

/// Live recording with the fallback (FFmpeg) method.
/// Without a real ffmpeg binary, this should fail with an IO/process error.
#[tokio::test]
async fn record_live_fallback_fails_without_ffmpeg() {
    use yt_dlp::events::RecordingMethod;

    let server = helpers::setup_e2e_server().await;
    let tmp = fixtures::temp_test_dir();
    let downloader = helpers::build_e2e_downloader(&server.uri(), tmp.path()).await;
    let video = helpers::load_e2e_live_video(&server.uri());

    let result = downloader
        .record_live(&video, tmp.path().join("fallback_recording.ts"))
        .with_method(RecordingMethod::Fallback)
        .with_max_duration(Duration::from_secs(2))
        .execute()
        .await;

    assert!(
        result.is_err(),
        "Fallback (FFmpeg) recording should fail without ffmpeg"
    );
}

/// Runs the fallback recorder with a shell script standing in for FFmpeg.
#[cfg(unix)]
async fn record_with_fake_ffmpeg(
    script: &str,
    token: tokio_util::sync::CancellationToken,
) -> yt_dlp::error::Result<yt_dlp::live::RecordingResult> {
    let tmp = fixtures::temp_test_dir();
    let libraries = yt_dlp::client::deps::Libraries::new(
        "/tmp/fake-yt-dlp".into(),
        crate::common::binaries::script(tmp.path(), "ffmpeg", script),
    );
    let downloader = yt_dlp::Downloader::builder(libraries, tmp.path()).build().await?;
    let video = helpers::load_e2e_live_video("http://127.0.0.1:1");

    let recording = downloader
        .record_live(&video, tmp.path().join("fallback.ts"))
        .with_method(yt_dlp::events::RecordingMethod::Fallback)
        .with_max_duration(Duration::from_millis(1500))
        .with_cancellation_token(token);
    tokio::time::timeout(Duration::from_secs(5), recording.execute())
        .await
        .expect("the recording must end")
}

#[cfg(unix)]
#[tokio::test]
async fn fallback_reports_the_ffmpeg_error() {
    let script = "echo 'Server returned 403 Forbidden' >&2; exit 1";

    let error = record_with_fake_ffmpeg(script, Default::default()).await.unwrap_err();

    assert!(error.to_string().contains("403 Forbidden"), "{error}");
}

#[cfg(unix)]
#[tokio::test]
async fn fallback_keeps_the_fraction_of_the_duration_and_sends_the_headers() {
    // Fails unless both options are given
    let script = r#"case "$*" in *-headers*user-agent*-t\ 1.500*) exit 0;; esac; echo "$*" >&2; exit 1"#;

    record_with_fake_ffmpeg(script, Default::default())
        .await
        .expect("wrong options");
}

#[cfg(unix)]
#[tokio::test]
async fn cancelling_the_fallback_lets_ffmpeg_finish_its_file() {
    let token = tokio_util::sync::CancellationToken::new();
    let canceller = token.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(300)).await;
        canceller.cancel();
    });
    // Like FFmpeg, ends on `q` and then completes the output, its last argument
    let script = r#"for last; do :; done; head -c 1 > /dev/null; echo done > "$last""#;

    let recording = record_with_fake_ffmpeg(script, token).await.expect("recording failed");

    assert_eq!(recording.total_bytes, 5);
}
