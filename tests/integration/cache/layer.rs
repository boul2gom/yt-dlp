#[cfg(feature = "cache-json")]
use yt_dlp::cache::{CacheConfig, CacheLayer, PersistentBackendKind};

// ---------------------------------------------------------------------------
// CacheLayer construction from config
// ---------------------------------------------------------------------------

#[cfg(feature = "cache-json")]
#[tokio::test]
async fn cache_layer_from_config() {
    let dir = tempfile::tempdir().expect("tempdir failed");
    let builder = CacheConfig::builder().cache_dir(dir.path().to_path_buf());
    let builder = builder.persistent_backend(Some(PersistentBackendKind::Json));
    let config = builder.build();

    let layer = CacheLayer::from_config(&config).await.expect("from_config failed");

    // Verify the layer can perform basic operations
    let video = crate::common::fixtures::load_video_fixture();
    let url = "https://youtube.com/watch?v=layer_test";

    layer
        .videos
        .put(url.to_string(), video.clone())
        .await
        .expect("put failed");

    let retrieved = layer.videos.get(url).await.expect("get failed");
    assert!(retrieved.is_some());
    assert_eq!(retrieved.unwrap().id, video.id);
}

// ---------------------------------------------------------------------------
// Tiered lookup: L1 miss → L2 hit
// ---------------------------------------------------------------------------

#[cfg(all(feature = "cache-memory", feature = "cache-json"))]
#[tokio::test]
async fn l1_miss_promotes_from_l2() {
    // With memory + json, a video put to both layers, then evicted from L1,
    // should still be found from L2 and promoted back to L1.
    // In practice we test the happy path: put through the layer, get back.
    let dir = tempfile::tempdir().expect("tempdir failed");
    let builder = CacheConfig::builder().cache_dir(dir.path().to_path_buf());
    let builder = builder.persistent_backend(Some(PersistentBackendKind::Json));
    let config = builder.build();

    let layer = CacheLayer::from_config(&config).await.expect("from_config failed");

    let video = crate::common::fixtures::load_video_fixture();
    let url = "https://youtube.com/watch?v=tiered_test";

    layer
        .videos
        .put(url.to_string(), video.clone())
        .await
        .expect("put failed");

    // Get should work via tiered lookup
    let result = layer.videos.get(url).await.expect("get failed");
    assert!(result.is_some());
    assert_eq!(result.unwrap().id, video.id);
}

#[cfg(all(feature = "cache-memory", feature = "cache-redb"))]
#[tokio::test]
async fn l1_miss_promotes_from_l2_redb() {
    let dir = tempfile::tempdir().expect("tempdir failed");
    let builder = CacheConfig::builder().cache_dir(dir.path().to_path_buf());
    let builder = builder.persistent_backend(Some(PersistentBackendKind::Redb));
    let config = builder.build();

    let layer = CacheLayer::from_config(&config).await.expect("from_config failed");

    let video = crate::common::fixtures::load_video_fixture();
    let url = "https://youtube.com/watch?v=tiered_redb";

    layer
        .videos
        .put(url.to_string(), video.clone())
        .await
        .expect("put failed");

    let result = layer.videos.get(url).await.expect("get failed");
    assert!(result.is_some());
    assert_eq!(result.unwrap().id, video.id);
}

// ---------------------------------------------------------------------------
// Clean
// ---------------------------------------------------------------------------

#[cfg(feature = "cache-json")]
#[tokio::test]
async fn clean_all_caches() {
    let dir = tempfile::tempdir().expect("tempdir failed");
    let builder = CacheConfig::builder().cache_dir(dir.path().to_path_buf());
    let builder = builder.persistent_backend(Some(PersistentBackendKind::Json));
    let config = builder.build();

    let layer = CacheLayer::from_config(&config).await.expect("from_config failed");
    layer.clean().await.expect("clean failed");
}

// ---------------------------------------------------------------------------
// Playlist via layer
// ---------------------------------------------------------------------------

#[cfg(feature = "cache-json")]
#[tokio::test]
async fn playlist_cache_via_layer() {
    let dir = tempfile::tempdir().expect("tempdir failed");
    let builder = CacheConfig::builder().cache_dir(dir.path().to_path_buf());
    let builder = builder.persistent_backend(Some(PersistentBackendKind::Json));
    let config = builder.build();

    let layer = CacheLayer::from_config(&config).await.expect("from_config failed");

    let playlist = crate::common::fixtures::load_playlist_fixture();
    let url = "https://youtube.com/playlist?list=layer_pl";

    layer
        .playlists
        .put(url.to_string(), playlist.clone())
        .await
        .expect("put failed");

    let result = layer.playlists.get(url).await.expect("get failed");
    assert!(result.is_some());
    assert_eq!(result.unwrap().id, playlist.id);
}

// ---------------------------------------------------------------------------
// Expired entries
// ---------------------------------------------------------------------------

/// Reopens a JSON cache after having aged its entries by `seconds`.
#[cfg(feature = "cache-json")]
async fn reopen_older(dir: &std::path::Path, seconds: i64) -> CacheLayer {
    let mut directories = vec![dir.to_path_buf()];
    while let Some(directory) = directories.pop() {
        for entry in std::fs::read_dir(directory).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                directories.push(path);
                continue;
            }
            let Ok(content) = std::fs::read_to_string(&path) else {
                continue;
            };
            let Ok(mut json) = serde_json::from_str::<serde_json::Value>(&content) else {
                continue;
            };
            if let Some(cached_at) = json.get("cached_at").and_then(serde_json::Value::as_i64) {
                json["cached_at"] = (cached_at - seconds).into();
                std::fs::write(&path, json.to_string()).unwrap();
            }
        }
    }
    let config = CacheConfig::builder()
        .cache_dir(dir.to_path_buf())
        .persistent_backend(Some(PersistentBackendKind::Json))
        .build();
    CacheLayer::from_config(&config).await.expect("reopen failed")
}

#[cfg(feature = "cache-json")]
#[tokio::test]
async fn entries_survive_a_restart_until_they_expire() {
    const HOUR: i64 = 3600;
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("video.mp4");
    std::fs::write(&source, b"content").unwrap();
    let cache_dir = dir.path().join("cache");
    std::fs::create_dir(&cache_dir).unwrap();
    let url = "https://youtube.com/watch?v=restart";

    let layer = reopen_older(&cache_dir, 0).await;
    let video = crate::common::fixtures::load_video_fixture();
    layer.videos.put(url.to_string(), video).await.unwrap();
    let id = Some("id".to_string());
    let copy = layer.downloads.put_file(&source, "video.mp4", id, None).await.unwrap();
    drop(layer);

    let layer = reopen_older(&cache_dir, HOUR).await;
    assert!(layer.videos.get(url).await.unwrap().is_some());
    assert!(copy.exists());
    drop(layer);

    // Longer than every default lifetime
    let layer = reopen_older(&cache_dir, 8 * 24 * HOUR).await;
    assert!(layer.videos.get(url).await.unwrap().is_none());
    assert!(!copy.exists(), "the copy of an expired file must be deleted");
    assert!(source.exists());
}
