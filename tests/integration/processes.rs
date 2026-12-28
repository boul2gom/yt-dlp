//! What the library asks yt-dlp and ffmpeg to do, checked with fake executables.

use std::path::Path;
use std::time::Duration;

use yt_dlp::Downloader;
use yt_dlp::executor::execute_command;

use crate::common::binaries::{logged_args, logging_libraries, script};
use crate::common::fixtures;

const TIMEOUT: Duration = Duration::from_secs(10);

async fn downloader(dir: &Path, json: &str) -> Downloader {
    Downloader::builder(logging_libraries(dir, json), dir)
        .build()
        .await
        .expect("build failed")
}

/// Returns `true` if `args` contains `flag` directly followed by `value`.
fn has_pair(args: &[String], flag: &str, value: &str) -> bool {
    args.windows(2).any(|pair| pair[0] == flag && pair[1] == value)
}

// ============================== yt-dlp ==============================

#[tokio::test]
async fn url_starting_with_a_dash_is_never_an_option() {
    let dir = tempfile::tempdir().unwrap();
    let downloader = downloader(dir.path(), &fixtures::load_json_string("video.json")).await;

    downloader
        .fetch_video_infos("--exec=touch pwned".to_string())
        .await
        .expect("fetch failed");

    let args = logged_args(dir.path(), "yt-dlp");
    assert_eq!(args[args.len() - 2..], ["--", "--exec=touch pwned"]);
}

/// What yt-dlp prints for a playlist: its entries do not repeat `_version`.
fn playlist_of(videos: usize) -> String {
    let mut entry: serde_json::Value = serde_json::from_str(&fixtures::load_json_string("video.json")).unwrap();
    let version = entry.as_object_mut().unwrap().remove("_version").unwrap();
    serde_json::json!({
        "_type": "playlist", "id": "PL1", "title": "A playlist", "extractor": "youtube:tab",
        "extractor_key": "YoutubeTab", "entries": vec![entry; videos], "_version": version,
    })
    .to_string()
}

#[tokio::test]
async fn video_link_that_names_a_playlist_gives_the_video() {
    let dir = tempfile::tempdir().unwrap();
    let downloader = downloader(dir.path(), &fixtures::load_json_string("video.json")).await;

    downloader
        .fetch_video_infos("https://www.youtube.com/watch?v=gXtp6C-3JKo&list=RDgXtp6C-3JKo&start_radio=1")
        .await
        .expect("fetch failed");

    let args = logged_args(dir.path(), "yt-dlp");
    assert!(args.contains(&"--no-playlist".to_string()), "{args:?}");
}

#[tokio::test]
async fn playlist_is_not_taken_for_a_video() {
    let url = "https://www.youtube.com/playlist?list=PL1";
    for videos in [0, 2] {
        let dir = tempfile::tempdir().unwrap();
        let downloader = downloader(dir.path(), &playlist_of(videos)).await;
        let error = downloader.fetch_video_infos(url).await.unwrap_err();
        assert!(error.to_string().contains(url), "{error}");
    }

    // Some sites wrap their only video in a playlist
    let dir = tempfile::tempdir().unwrap();
    let downloader = downloader(dir.path(), &playlist_of(1)).await;
    let video = downloader.fetch_video_infos(url).await.expect("fetch failed");
    assert_eq!(video.id, "gXtp6C-3JKo");
    assert!(!video.formats.is_empty());
}

#[tokio::test]
async fn flat_playlist_entries_get_distinct_indices() {
    let mut json: serde_json::Value = serde_json::from_str(&fixtures::load_json_string("playlist.json")).unwrap();
    for entry in json["entries"].as_array_mut().unwrap() {
        entry.as_object_mut().unwrap().remove("playlist_index");
    }
    let dir = tempfile::tempdir().unwrap();
    let downloader = downloader(dir.path(), &json.to_string()).await;

    let playlist = downloader
        .fetch_playlist_infos("https://www.youtube.com/playlist?list=PL1".to_string())
        .await
        .expect("fetch failed");

    let indices: Vec<_> = playlist.entries.iter().map(|entry| entry.index).collect();
    assert_eq!(indices, [Some(1), Some(2), Some(3), Some(4), Some(5)]);
}

#[tokio::test]
async fn expired_url_is_refreshed_once() {
    let dir = tempfile::tempdir().unwrap();
    let downloader = downloader(dir.path(), &fixtures::load_json_string("video.json")).await;
    let attempts = std::sync::atomic::AtomicUsize::new(0);

    for (status, expected_attempts) in [(403, 2), (404, 1)] {
        attempts.store(0, std::sync::atomic::Ordering::Relaxed);
        let result: Result<(), _> = downloader
            .execute_with_retry("https://www.youtube.com/watch?v=1".to_string(), |_| {
                attempts.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let url = "https://example.com/media".to_string();
                async move { Err(yt_dlp::error::Error::UnexpectedStatus { status, url }) }
            })
            .await;

        assert!(result.is_err());
        assert_eq!(
            attempts.load(std::sync::atomic::Ordering::Relaxed),
            expected_attempts,
            "{status}"
        );
    }
}

// ============================== ffmpeg ==============================

#[tokio::test]
async fn embedded_subtitles_use_a_codec_the_container_accepts() {
    for (output, codec) in [("out.mp4", "mov_text"), ("out.webm", "webvtt"), ("out.mkv", "copy")] {
        let dir = tempfile::tempdir().unwrap();
        let downloader = downloader(dir.path(), "{}").await;

        downloader
            .embed_subtitles(dir.path().join("in.mp4"), dir.path().join("in.srt"), output)
            .await
            .expect("embedding failed");

        let args = logged_args(dir.path(), "ffmpeg");
        assert!(has_pair(&args, "-c:s", codec), "{output}: {args:?}");
        assert!(
            has_pair(&args, "-map", "0:a?"),
            "a silent video must be accepted: {args:?}"
        );
    }
}

// ============================== Process execution ==============================

#[tokio::test]
async fn failed_command_with_non_ascii_stderr_is_reported() {
    // The preview is only built when a subscriber listens
    let subscriber = tracing_subscriber::fmt().with_writer(std::io::sink).finish();
    let _guard = tracing::subscriber::set_default(subscriber);
    let dir = tempfile::tempdir().unwrap();
    let message = format!("{}é", "x".repeat(99));
    let failing = script(dir.path(), "failing", &format!("printf '{message}' >&2; exit 3"));

    let error = execute_command(failing, &[], TIMEOUT).await.unwrap_err();

    assert!(error.to_string().contains(&message), "{error}");
}

#[tokio::test]
async fn dropping_a_command_kills_the_process() {
    let dir = tempfile::tempdir().unwrap();
    let marker = dir.path().join("survived");
    let slow = script(dir.path(), "slow", &format!("sleep 1; touch '{}'", marker.display()));

    let result = tokio::time::timeout(Duration::from_millis(300), execute_command(slow, &[], TIMEOUT)).await;
    assert!(result.is_err(), "the command should still be running");

    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert!(!marker.exists(), "the process outlived the caller");
}

#[tokio::test]
async fn command_cannot_wait_for_keyboard_input() {
    let dir = tempfile::tempdir().unwrap();
    let asking = script(dir.path(), "asking", "read answer; echo done");

    let output = execute_command(asking, &[], TIMEOUT).await.expect("command failed");

    assert_eq!(output.stdout.trim(), "done");
}
