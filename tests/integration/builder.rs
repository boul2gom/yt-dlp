use std::path::PathBuf;
use std::time::Duration;

use assert_matches::assert_matches;
use yt_dlp::client::deps::Libraries;
use yt_dlp::client::proxy::{ProxyConfig, ProxyType};
use yt_dlp::download::SpeedProfile;
use yt_dlp::error::Error;
use yt_dlp::extractor::ExtractorBase;
use yt_dlp::{Downloader, DownloaderBuilder};

fn fake_libraries() -> Libraries {
    Libraries::new(PathBuf::from("/tmp/fake-yt-dlp"), PathBuf::from("/tmp/fake-ffmpeg"))
}

fn has_proxy_arg_pair(args: &[String], expected_url: &str) -> bool {
    args.windows(2)
        .any(|pair| pair[0] == "--proxy" && pair[1] == expected_url)
}

// ---------------------------------------------------------------------------
// Basic build
// ---------------------------------------------------------------------------

#[tokio::test]
async fn build_with_defaults() {
    let dir = tempfile::tempdir().expect("tempdir failed");
    let downloader = DownloaderBuilder::new(fake_libraries(), dir.path())
        .build()
        .await
        .expect("build failed");

    assert_eq!(downloader.output_dir(), dir.path());
    assert!(downloader.args().is_empty());
    assert!(downloader.proxy().is_none());
    assert!(
        !downloader
            .youtube_extractor()
            .build_base_args()
            .iter()
            .any(|a| a == "--proxy"),
        "youtube extractor should not receive --proxy by default"
    );
    assert!(
        !downloader
            .generic_extractor()
            .build_base_args()
            .iter()
            .any(|a| a == "--proxy"),
        "generic extractor should not receive --proxy by default"
    );
}

// ---------------------------------------------------------------------------
// with_args
// ---------------------------------------------------------------------------

#[tokio::test]
async fn build_with_args() {
    let dir = tempfile::tempdir().expect("tempdir failed");
    let downloader = DownloaderBuilder::new(fake_libraries(), dir.path())
        .with_args(vec!["--no-playlist".into(), "--flat-playlist".into()])
        .build()
        .await
        .expect("build failed");

    assert!(downloader.args().contains(&"--no-playlist".to_string()));
    assert!(downloader.args().contains(&"--flat-playlist".to_string()));
}

// ---------------------------------------------------------------------------
// add_arg
// ---------------------------------------------------------------------------

#[tokio::test]
async fn build_with_add_arg() {
    let dir = tempfile::tempdir().expect("tempdir failed");
    let downloader = DownloaderBuilder::new(fake_libraries(), dir.path())
        .add_arg("--no-check-certificates")
        .build()
        .await
        .expect("build failed");

    assert!(downloader.args().contains(&"--no-check-certificates".to_string()));
}

// ---------------------------------------------------------------------------
// with_timeout
// ---------------------------------------------------------------------------

#[tokio::test]
async fn build_with_timeout() {
    let dir = tempfile::tempdir().expect("tempdir failed");
    let timeout = Duration::from_secs(120);

    let downloader = DownloaderBuilder::new(fake_libraries(), dir.path())
        .with_timeout(timeout)
        .build()
        .await
        .expect("build failed");

    assert_eq!(downloader.timeout(), timeout);
}

// ---------------------------------------------------------------------------
// with_user_agent
// ---------------------------------------------------------------------------

#[tokio::test]
async fn build_with_user_agent() {
    let dir = tempfile::tempdir().expect("tempdir failed");
    let downloader = DownloaderBuilder::new(fake_libraries(), dir.path())
        .with_user_agent("test-agent/1.0")
        .build()
        .await
        .expect("build failed");

    assert_eq!(downloader.user_agent(), Some("test-agent/1.0"));
}

// ---------------------------------------------------------------------------
// with_cookies adds arg
// ---------------------------------------------------------------------------

#[tokio::test]
async fn build_with_cookies() {
    let dir = tempfile::tempdir().expect("tempdir failed");
    let downloader = DownloaderBuilder::new(fake_libraries(), dir.path())
        .with_cookies("/tmp/cookies.txt")
        .build()
        .await
        .expect("build failed");

    assert!(
        downloader.args().iter().any(|a| a.contains("--cookies")),
        "args should contain --cookies, got: {:?}",
        downloader.args()
    );
}

// ---------------------------------------------------------------------------
// with_cookies_from_browser adds arg
// ---------------------------------------------------------------------------

#[tokio::test]
async fn build_with_cookies_from_browser() {
    let dir = tempfile::tempdir().expect("tempdir failed");
    let downloader = DownloaderBuilder::new(fake_libraries(), dir.path())
        .with_cookies_from_browser("chrome")
        .build()
        .await
        .expect("build failed");

    assert!(
        downloader.args().iter().any(|a| a.contains("--cookies-from-browser")),
        "args should contain --cookies-from-browser"
    );
}

// ---------------------------------------------------------------------------
// with_netrc adds arg
// ---------------------------------------------------------------------------

#[tokio::test]
async fn build_with_netrc() {
    let dir = tempfile::tempdir().expect("tempdir failed");
    let downloader = DownloaderBuilder::new(fake_libraries(), dir.path())
        .with_netrc()
        .build()
        .await
        .expect("build failed");

    assert!(
        downloader.args().contains(&"--netrc".to_string()),
        "args should contain --netrc"
    );
}

// ---------------------------------------------------------------------------
// with_speed_profile
// ---------------------------------------------------------------------------

#[tokio::test]
async fn build_with_speed_profile() {
    let dir = tempfile::tempdir().expect("tempdir failed");
    let downloader = DownloaderBuilder::new(fake_libraries(), dir.path())
        .with_speed_profile(SpeedProfile::Aggressive)
        .build()
        .await
        .expect("build failed");

    assert_eq!(downloader.download_manager().speed_profile(), SpeedProfile::Aggressive);
}

// ---------------------------------------------------------------------------
// with_max_concurrent_downloads
// ---------------------------------------------------------------------------

#[tokio::test]
async fn build_with_max_concurrent_downloads() {
    let dir = tempfile::tempdir().expect("tempdir failed");
    let downloader = DownloaderBuilder::new(fake_libraries(), dir.path())
        .with_max_concurrent_downloads(2)
        .build()
        .await
        .expect("build failed");

    // The download manager should have the configured limit
    assert!(downloader.download_manager().parallel_segments() > 0);
}

// ---------------------------------------------------------------------------
// with_proxy
// ---------------------------------------------------------------------------

#[tokio::test]
async fn build_with_proxy() {
    let dir = tempfile::tempdir().expect("tempdir failed");
    let proxy = ProxyConfig::new(ProxyType::Http, "http://127.0.0.1:8080");

    let downloader = DownloaderBuilder::new(fake_libraries(), dir.path())
        .with_proxy(proxy)
        .build()
        .await
        .expect("build failed");

    assert!(downloader.proxy().is_some());
    assert!(
        downloader.args().iter().any(|a| a == "--proxy"),
        "args should contain --proxy"
    );
}

#[tokio::test]
async fn build_with_invalid_proxy_returns_error() {
    let dir = tempfile::tempdir().expect("tempdir failed");
    let invalid_proxy = ProxyConfig::new(ProxyType::Http, "http://alice:secret@[::1");

    let result = DownloaderBuilder::new(fake_libraries(), dir.path())
        .with_proxy(invalid_proxy)
        .build()
        .await;

    assert_matches!(
        result,
        Err(Error::Http { url, context, .. })
            if context == "Invalid proxy configuration"
                && url.contains("[REDACTED]")
                && !url.contains("secret")
    );
}

// ---------------------------------------------------------------------------
// with_cache_config (feature: cache)
// ---------------------------------------------------------------------------

#[cfg(feature = "cache-json")]
#[tokio::test]
async fn build_with_cache() {
    let dir = tempfile::tempdir().expect("tempdir failed");
    let cache_dir = dir.path().join("cache");

    let downloader = DownloaderBuilder::new(fake_libraries(), dir.path())
        .with_cache_config(
            yt_dlp::cache::config::CacheConfig::builder()
                .cache_dir(cache_dir.clone())
                .persistent_backend(Some(yt_dlp::cache::PersistentBackendKind::Json))
                .build(),
        )
        .build()
        .await
        .expect("build failed");

    assert!(downloader.cache().is_some());
}

// ---------------------------------------------------------------------------
// Event bus is always created
// ---------------------------------------------------------------------------

#[tokio::test]
async fn event_bus_created() {
    let dir = tempfile::tempdir().expect("tempdir failed");
    let downloader = DownloaderBuilder::new(fake_libraries(), dir.path())
        .build()
        .await
        .expect("build failed");

    // Bus should exist and be functional
    let bus = downloader.event_bus();
    // Subscriber count can be > 0 if statistics or other features create subscribers
    let _count = bus.subscriber_count();
}

// ---------------------------------------------------------------------------
// Output directory created
// ---------------------------------------------------------------------------

#[tokio::test]
async fn output_directory_created() {
    let dir = tempfile::tempdir().expect("tempdir failed");
    let output = dir.path().join("new_output");

    let _downloader = DownloaderBuilder::new(fake_libraries(), &output)
        .build()
        .await
        .expect("build failed");

    assert!(output.exists(), "output directory should be created");
}

// ---------------------------------------------------------------------------
// Display
// ---------------------------------------------------------------------------

#[test]
fn display() {
    let builder = DownloaderBuilder::new(fake_libraries(), "/tmp/output");
    let display = format!("{builder}");
    assert!(display.contains("DownloaderBuilder"));
    assert!(display.contains("/tmp/output"));
}

// ---------------------------------------------------------------------------
// Setters post-build
// ---------------------------------------------------------------------------

#[tokio::test]
async fn post_build_setters() {
    let dir = tempfile::tempdir().expect("tempdir failed");
    let mut downloader = DownloaderBuilder::new(fake_libraries(), dir.path())
        .build()
        .await
        .expect("build failed");

    downloader.set_user_agent("new-agent");
    assert_eq!(downloader.user_agent(), Some("new-agent"));

    downloader.set_timeout(Duration::from_secs(999));
    assert_eq!(downloader.timeout(), Duration::from_secs(999));

    downloader.set_args(vec!["--arg1".into()]);
    assert_eq!(downloader.args(), &["--arg1"]);

    downloader.add_arg("--arg2");
    assert!(downloader.args().contains(&"--arg2".to_string()));
}

// ---------------------------------------------------------------------------
// Shutdown
// ---------------------------------------------------------------------------

#[tokio::test]
async fn shutdown_and_check() {
    let dir = tempfile::tempdir().expect("tempdir failed");
    let downloader = DownloaderBuilder::new(fake_libraries(), dir.path())
        .build()
        .await
        .expect("build failed");

    assert!(!downloader.is_shutdown_requested());
    downloader.shutdown();
    assert!(downloader.is_shutdown_requested());
}

// ---------------------------------------------------------------------------
// Extractor proxy propagation
// ---------------------------------------------------------------------------

#[tokio::test]
async fn build_with_proxy_propagates_to_extractors() {
    let dir = tempfile::tempdir().expect("tempdir failed");
    let proxy_url = "http://127.0.0.1:8080";
    let proxy = ProxyConfig::new(ProxyType::Http, proxy_url);

    let downloader = DownloaderBuilder::new(fake_libraries(), dir.path())
        .with_proxy(proxy)
        .build()
        .await
        .expect("build failed");

    assert!(
        has_proxy_arg_pair(&downloader.youtube_extractor().build_base_args(), proxy_url),
        "youtube extractor args should contain --proxy {proxy_url}"
    );
    assert!(
        has_proxy_arg_pair(&downloader.generic_extractor().build_base_args(), proxy_url),
        "generic extractor args should contain --proxy {proxy_url}"
    );
}

#[tokio::test]
async fn build_with_proxy_auth_propagates_to_extractors() {
    let dir = tempfile::tempdir().expect("tempdir failed");
    let proxy = ProxyConfig::new(ProxyType::Http, "http://127.0.0.1:8080").with_auth("alice", "s3cr3t");
    let expected_url = "http://alice:s3cr3t@127.0.0.1:8080";

    let downloader = DownloaderBuilder::new(fake_libraries(), dir.path())
        .with_proxy(proxy)
        .build()
        .await
        .expect("build failed");

    assert!(
        has_proxy_arg_pair(&downloader.youtube_extractor().build_base_args(), expected_url),
        "youtube extractor args should include proxy auth URL"
    );
    assert!(
        has_proxy_arg_pair(&downloader.generic_extractor().build_base_args(), expected_url),
        "generic extractor args should include proxy auth URL"
    );
}

// ---------------------------------------------------------------------------
// Options reach yt-dlp
// ---------------------------------------------------------------------------

/// Asserts that both extractors run yt-dlp with `expected` and time out after `timeout`.
fn assert_extractors_use(downloader: &Downloader, expected: &[&str], timeout: Duration) {
    let extractors: [&dyn ExtractorBase; 2] = [downloader.youtube_extractor(), downloader.generic_extractor()];
    for extractor in extractors {
        let args = extractor.build_base_args();
        for arg in expected {
            assert!(args.iter().any(|a| a == arg), "missing {arg} in {args:?}");
        }
        assert_eq!(extractor.timeout(), timeout);
    }
}

#[tokio::test]
async fn options_reach_both_extractors() {
    let dir = tempfile::tempdir().expect("tempdir failed");
    let mut downloader = DownloaderBuilder::new(fake_libraries(), dir.path())
        .with_args(vec!["--geo-bypass".to_string()])
        .with_user_agent("agent/1")
        .with_timeout(Duration::from_secs(7))
        .with_proxy(ProxyConfig::new(ProxyType::Http, "http://127.0.0.1:8080"))
        .with_cookies("cookies.txt")
        .build()
        .await
        .expect("build failed");
    let connection = ["--proxy", "http://127.0.0.1:8080", "--cookies=cookies.txt"];
    assert_extractors_use(&downloader, &connection, Duration::from_secs(7));
    assert_extractors_use(
        &downloader,
        &["--geo-bypass", "--user-agent=agent/1"],
        Duration::from_secs(7),
    );

    downloader
        .set_args(vec!["--force-ipv4".to_string()])
        .add_arg("--no-playlist")
        .set_user_agent("agent/2")
        .set_timeout(Duration::from_secs(9))
        .set_netrc();

    // Replacing the custom arguments must not silently drop the proxy
    assert_extractors_use(&downloader, &connection, Duration::from_secs(9));
    let changed = ["--force-ipv4", "--no-playlist", "--user-agent=agent/2", "--netrc"];
    assert_extractors_use(&downloader, &changed, Duration::from_secs(9));
    let args = downloader.generic_extractor().build_base_args();
    assert!(!args.iter().any(|a| a == "--geo-bypass" || a == "--user-agent=agent/1"));
}
