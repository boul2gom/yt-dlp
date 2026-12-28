use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};
use yt_dlp::client::deps::github::GitHubFetcher;
use yt_dlp::client::deps::ytdlp::YoutubeFetcher;
use yt_dlp::client::deps::{Asset, Libraries, LibraryInstaller, Release, WantedRelease};
use yt_dlp::utils::platform::{Architecture, Platform};

// ---------------------------------------------------------------------------
// GitHubFetcher Display and construction
// ---------------------------------------------------------------------------

#[test]
fn display_github_fetcher_shows_repo_info() {
    let fetcher = GitHubFetcher::new("owner", "repo");
    let display = format!("{}", fetcher);
    assert!(display.contains("GitHubFetcher"));
    assert!(display.contains("owner"));
    assert!(display.contains("repo"));
}

#[test]
fn debug_github_fetcher_returns_nonempty_string() {
    let fetcher = GitHubFetcher::new("yt-dlp", "yt-dlp");
    let debug = format!("{:?}", fetcher);
    assert!(!debug.is_empty());
}

// ---------------------------------------------------------------------------
// Release / Asset / WantedRelease Display
// ---------------------------------------------------------------------------

#[test]
fn display_release_shows_tag_and_asset_count() {
    let release = Release {
        tag_name: "v1.2.3".to_string(),
        assets: vec![],
    };
    let display = format!("{}", release);
    assert!(display.contains("Release"));
    assert!(display.contains("v1.2.3"));
    assert!(display.contains("assets=0"));
}

#[test]
fn display_asset_shows_name() {
    let asset = Asset {
        name: "yt-dlp_linux".to_string(),
        download_url: "https://github.com/yt-dlp/yt-dlp/releases/download/v1/yt-dlp_linux".to_string(),
        digest: None,
    };
    let display = format!("{}", asset);
    assert!(display.contains("Asset"));
    assert!(display.contains("yt-dlp_linux"));
}

#[test]
fn display_wanted_release_without_checksum_shows_none() {
    let release = WantedRelease {
        name: "yt-dlp_linux".to_string(),
        url: "https://example.com/yt-dlp".to_string(),
        checksum: None,
    };
    let display = format!("{}", release);
    assert!(display.contains("WantedRelease"));
    assert!(display.contains("none")); // no checksum
}

#[test]
fn display_wanted_release_with_checksum_shows_hash() {
    let release = WantedRelease {
        name: "yt-dlp_linux".to_string(),
        url: "https://example.com/yt-dlp".to_string(),
        checksum: Some("abc123".to_string()),
    };
    let display = format!("{}", release);
    assert!(display.contains("abc123"));
}

// ---------------------------------------------------------------------------
// LibraryInstaller / Libraries Display
// ---------------------------------------------------------------------------

#[test]
fn display_library_installer_shows_path() {
    let installer = LibraryInstaller::new("/tmp/libs".into());
    let display = format!("{}", installer);
    assert!(display.contains("LibraryInstaller"));
    assert!(display.contains("libs"));
}

#[test]
fn display_libraries_shows_both_paths() {
    let libs = Libraries::new("/tmp/libs/yt-dlp".into(), "/tmp/libs/ffmpeg".into());
    let display = format!("{}", libs);
    assert!(display.contains("Libraries"));
    assert!(display.contains("yt-dlp"));
    assert!(display.contains("ffmpeg"));
}

// ---------------------------------------------------------------------------
// WantedRelease::download — wiremock server, with and without checksum
// ---------------------------------------------------------------------------

#[tokio::test]
async fn wanted_release_download_succeeds() {
    let server = MockServer::start().await;

    let content = b"fake binary content";
    Mock::given(method("GET"))
        .and(path("/release/asset"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(content.as_slice()))
        .mount(&server)
        .await;

    let release = WantedRelease {
        name: "asset".to_string(),
        url: format!("{}/release/asset", server.uri()),
        checksum: None,
    };

    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("asset");
    release.download(dest.clone()).await.expect("download should succeed");

    assert!(dest.exists(), "downloaded file should exist");
    assert_eq!(std::fs::read(&dest).unwrap(), content);
}

#[tokio::test]
async fn wanted_release_download_checksum_mismatch_fails() {
    let server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/release/asset"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(b"fake content".as_slice()))
        .mount(&server)
        .await;

    let release = WantedRelease {
        name: "asset".to_string(),
        url: format!("{}/release/asset", server.uri()),
        checksum: Some("0000000000000000000000000000000000000000000000000000000000000000".to_string()),
    };

    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("asset");
    let result = release.download(dest.clone()).await;

    assert!(result.is_err(), "download with wrong checksum should fail");
    // File should be deleted on checksum mismatch
    assert!(!dest.exists(), "invalid file should be removed after checksum failure");
}

// ---------------------------------------------------------------------------
// yt-dlp: choice and installation of the archives
// ---------------------------------------------------------------------------

#[test]
fn youtube_archive_is_preferred_to_the_single_executable() {
    let release = |names: &[&str]| Release {
        tag_name: "1".to_string(),
        assets: names
            .iter()
            .map(|name| Asset {
                name: name.to_string(),
                download_url: String::new(),
                digest: None,
            })
            .collect(),
    };
    let chosen = |release: &Release, platform, architecture| {
        YoutubeFetcher::select_asset(release, &platform, &architecture).map(|asset| asset.name.clone())
    };
    let official = release(&[
        "yt-dlp.exe",
        "yt-dlp_linux",
        "yt-dlp_linux.zip",
        "yt-dlp_linux_armv7l.zip",
        "yt-dlp_macos",
        "yt-dlp_macos.zip",
        "yt-dlp_win.zip",
    ]);

    let mac = chosen(&official, Platform::Mac, Architecture::Aarch64);
    assert_eq!(mac.as_deref(), Some("yt-dlp_macos.zip"));
    let linux = chosen(&official, Platform::Linux, Architecture::X64);
    assert_eq!(linux.as_deref(), Some("yt-dlp_linux.zip"));
    let arm = chosen(&official, Platform::Linux, Architecture::Armv7l);
    assert_eq!(arm.as_deref(), Some("yt-dlp_linux_armv7l.zip"));
    let windows = chosen(&official, Platform::Windows, Architecture::X64);
    assert_eq!(windows.as_deref(), Some("yt-dlp_win.zip"));

    // A fork may only publish the executables
    let fork = release(&["yt-dlp_macos"]);
    let mac = chosen(&fork, Platform::Mac, Architecture::Aarch64);
    assert_eq!(mac.as_deref(), Some("yt-dlp_macos"));
}

/// Serves an archive that holds `files`, whose content is `content`.
async fn serve_archive(files: &[&str], content: &str) -> (MockServer, WantedRelease) {
    let mut archive = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for file in files {
        archive
            .start_file(*file, zip::write::SimpleFileOptions::default())
            .unwrap();
        std::io::Write::write_all(&mut archive, content.as_bytes()).unwrap();
    }
    let body = archive.finish().unwrap().into_inner();
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(body))
        .mount(&server)
        .await;
    let release = WantedRelease {
        name: "yt-dlp_macos.zip".to_string(),
        url: server.uri(),
        checksum: None,
    };
    (server, release)
}

#[tokio::test]
async fn youtube_archive_is_installed_then_replaced() {
    let dir = tempfile::tempdir().unwrap();
    let installer = LibraryInstaller::new(dir.path().to_path_buf());
    let path = dir.path().join("yt-dlp");

    let (_old_server, old) = serve_archive(&["yt-dlp_macos", "_internal/old"], "1").await;
    installer.install_youtube_release(&old, &path).await.unwrap();
    let (_new_server, new) = serve_archive(&["yt-dlp_macos", "_internal/new"], "2").await;
    installer.install_youtube_release(&new, &path).await.unwrap();

    assert_eq!(std::fs::read_to_string(&path).unwrap(), "2");
    assert!(dir.path().join("_internal/new").exists());
    assert!(!dir.path().join("_internal/old").exists());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_ne!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o111, 0);
    }

    // An archive without yt-dlp leaves the installed one alone
    let (_bad_server, bad) = serve_archive(&["other"], "3").await;
    assert!(installer.install_youtube_release(&bad, &path).await.is_err());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "2");
    assert_eq!(
        std::fs::read_dir(dir.path()).unwrap().count(),
        2,
        "only yt-dlp and its folder"
    );
}

#[tokio::test]
async fn failed_youtube_replacement_keeps_the_installed_folder() {
    let dir = tempfile::tempdir().unwrap();
    let installer = LibraryInstaller::new(dir.path().to_path_buf());
    std::fs::create_dir(dir.path().join("_internal")).unwrap();
    std::fs::write(dir.path().join("_internal/old"), "1").unwrap();
    // A folder cannot be replaced by the executable, like a running yt-dlp on Windows
    let path = dir.path().join("yt-dlp");
    std::fs::create_dir(&path).unwrap();

    let (_server, new) = serve_archive(&["yt-dlp_macos", "_internal/new"], "2").await;
    assert!(installer.install_youtube_release(&new, &path).await.is_err());

    assert!(dir.path().join("_internal/old").exists());
    assert!(!dir.path().join("_internal/new").exists());
}
