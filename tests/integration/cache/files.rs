use std::path::Path;
use std::time::Duration;

use yt_dlp::cache::{CacheConfig, DownloadCache, PersistentBackendKind};

// ---------------------------------------------------------------------------
// calculate_file_hash
// ---------------------------------------------------------------------------

#[tokio::test]
async fn calculate_file_hash_deterministic() {
    let dir = tempfile::tempdir().expect("tempdir failed");
    let path = dir.path().join("content.bin");
    tokio::fs::write(&path, b"deterministic content")
        .await
        .expect("write failed");

    let hash1 = DownloadCache::calculate_file_hash(&path).await.expect("hash 1 failed");
    let hash2 = DownloadCache::calculate_file_hash(&path).await.expect("hash 2 failed");
    assert_eq!(hash1, hash2, "same file should always produce the same hash");
}

#[tokio::test]
async fn calculate_file_hash_different_contents() {
    let dir = tempfile::tempdir().expect("tempdir failed");

    let path_a = dir.path().join("a.bin");
    let path_b = dir.path().join("b.bin");
    tokio::fs::write(&path_a, b"content A").await.expect("write a");
    tokio::fs::write(&path_b, b"content B").await.expect("write b");

    let hash_a = DownloadCache::calculate_file_hash(&path_a)
        .await
        .expect("hash a failed");
    let hash_b = DownloadCache::calculate_file_hash(&path_b)
        .await
        .expect("hash b failed");
    assert_ne!(hash_a, hash_b, "different contents should produce different hashes");
}

// ---------------------------------------------------------------------------
// put_file + get_by_hash
// ---------------------------------------------------------------------------

#[tokio::test]
async fn put_file_and_get_by_hash() {
    let dir = tempfile::tempdir().expect("tempdir failed");
    let cache = DownloadCache::new(
        &yt_dlp::cache::config::CacheConfig::builder()
            .cache_dir(dir.path().to_path_buf())
            .persistent_backend(Some(yt_dlp::cache::PersistentBackendKind::Json))
            .build(),
        None,
    )
    .await
    .expect("cache creation failed");

    let src = dir.path().join("video.mp4");
    tokio::fs::write(&src, b"fake mp4 content").await.expect("write failed");

    let hash = DownloadCache::calculate_file_hash(&src).await.expect("hash failed");

    cache
        .put_file(&src, "video.mp4", Some("video_put_hash".to_string()), None)
        .await
        .expect("put_file failed");

    let result = cache.get_by_hash(&hash).await.expect("get_by_hash failed");
    assert!(result.is_some(), "expected cache hit after put_file");

    let (cached, _path) = result.unwrap();
    assert_eq!(cached.filename, "video.mp4");
}

#[tokio::test]
async fn put_file_miss_returns_none() {
    let dir = tempfile::tempdir().expect("tempdir failed");
    let cache = DownloadCache::new(
        &yt_dlp::cache::config::CacheConfig::builder()
            .cache_dir(dir.path().to_path_buf())
            .persistent_backend(Some(yt_dlp::cache::PersistentBackendKind::Json))
            .build(),
        None,
    )
    .await
    .expect("cache creation failed");

    let result = cache.get_by_hash("no_such_hash_xyz").await.expect("get_by_hash failed");
    assert!(result.is_none());
}

// ---------------------------------------------------------------------------
// put_file + get_by_video_and_format
// ---------------------------------------------------------------------------

#[tokio::test]
async fn put_file_and_get_by_video_and_format() {
    let dir = tempfile::tempdir().expect("tempdir failed");
    let cache = DownloadCache::new(
        &yt_dlp::cache::config::CacheConfig::builder()
            .cache_dir(dir.path().to_path_buf())
            .persistent_backend(Some(yt_dlp::cache::PersistentBackendKind::Json))
            .build(),
        None,
    )
    .await
    .expect("cache creation failed");

    let src = dir.path().join("video_vf.mp4");
    tokio::fs::write(&src, b"fake mp4 content for vf test")
        .await
        .expect("write failed");

    let video = crate::common::fixtures::load_video_fixture();
    let format = video.formats.first().expect("fixture has no formats");

    cache
        .put_file(&src, "video_vf.mp4", Some(video.id.clone()), Some(format))
        .await
        .expect("put_file failed");

    let result = cache
        .get_by_video_and_format(&video.id, &format.format_id)
        .await
        .expect("get_by_video_and_format failed");

    assert!(result.is_some(), "expected hit by video and format after put");
    assert_eq!(result.unwrap().0.video_id, Some(video.id.clone()));
}

#[tokio::test]
async fn get_by_video_and_format_miss_returns_none() {
    let dir = tempfile::tempdir().expect("tempdir failed");
    let cache = DownloadCache::new(
        &yt_dlp::cache::config::CacheConfig::builder()
            .cache_dir(dir.path().to_path_buf())
            .persistent_backend(Some(yt_dlp::cache::PersistentBackendKind::Json))
            .build(),
        None,
    )
    .await
    .expect("cache creation failed");

    let result = cache
        .get_by_video_and_format("no_video", "no_format")
        .await
        .expect("get failed");
    assert!(result.is_none());
}

// ---------------------------------------------------------------------------
// put_thumbnail + get_thumbnail_by_video_id
// ---------------------------------------------------------------------------

#[tokio::test]
async fn put_thumbnail_and_get_by_video_id() {
    let dir = tempfile::tempdir().expect("tempdir failed");
    let cache = DownloadCache::new(
        &yt_dlp::cache::config::CacheConfig::builder()
            .cache_dir(dir.path().to_path_buf())
            .persistent_backend(Some(yt_dlp::cache::PersistentBackendKind::Json))
            .build(),
        None,
    )
    .await
    .expect("cache creation failed");

    let thumb = dir.path().join("thumb.jpg");
    tokio::fs::write(&thumb, &[0xFF, 0xD8, 0xFF, 0xE0])
        .await
        .expect("write thumbnail");

    cache
        .put_thumbnail(&thumb, "thumb.jpg", "vid_thumb_test".to_string())
        .await
        .expect("put_thumbnail failed");

    let result = cache
        .get_thumbnail_by_video_id("vid_thumb_test")
        .await
        .expect("get_thumbnail_by_video_id failed");
    assert!(result.is_some(), "expected thumbnail hit after put");
}

#[tokio::test]
async fn thumbnail_miss_returns_none() {
    let dir = tempfile::tempdir().expect("tempdir failed");
    let cache = DownloadCache::new(
        &yt_dlp::cache::config::CacheConfig::builder()
            .cache_dir(dir.path().to_path_buf())
            .persistent_backend(Some(yt_dlp::cache::PersistentBackendKind::Json))
            .build(),
        None,
    )
    .await
    .expect("cache creation failed");

    let result = cache
        .get_thumbnail_by_video_id("nonexistent_video_id")
        .await
        .expect("get_thumbnail_by_video_id failed");
    assert!(result.is_none());
}

// ---------------------------------------------------------------------------
// put_subtitle_file + get_subtitle_by_language
// ---------------------------------------------------------------------------

#[tokio::test]
async fn put_subtitle_and_get_by_language() {
    let dir = tempfile::tempdir().expect("tempdir failed");
    let cache = DownloadCache::new(
        &yt_dlp::cache::config::CacheConfig::builder()
            .cache_dir(dir.path().to_path_buf())
            .persistent_backend(Some(yt_dlp::cache::PersistentBackendKind::Json))
            .build(),
        None,
    )
    .await
    .expect("cache creation failed");

    let sub = dir.path().join("sub_en.srt");
    tokio::fs::write(&sub, b"1\n00:00:01,000 --> 00:00:04,000\nHello\n")
        .await
        .expect("write subtitle");

    cache
        .put_subtitle_file(&sub, "sub_en.srt", "vid_sub_test".to_string(), "en".to_string())
        .await
        .expect("put_subtitle_file failed");

    let result = cache
        .get_subtitle_by_language("vid_sub_test", "en")
        .await
        .expect("get_subtitle_by_language failed");
    assert!(result.is_some(), "expected subtitle hit after put");
    assert_eq!(result.unwrap().0.language_code, Some("en".to_string()));
}

#[tokio::test]
async fn subtitle_wrong_language_returns_none() {
    let dir = tempfile::tempdir().expect("tempdir failed");
    let cache = DownloadCache::new(
        &yt_dlp::cache::config::CacheConfig::builder()
            .cache_dir(dir.path().to_path_buf())
            .persistent_backend(Some(yt_dlp::cache::PersistentBackendKind::Json))
            .build(),
        None,
    )
    .await
    .expect("cache creation failed");

    let sub = dir.path().join("sub_de.srt");
    tokio::fs::write(&sub, b"1\n00:00:01,000 --> 00:00:04,000\nHallo\n")
        .await
        .expect("write subtitle");

    cache
        .put_subtitle_file(&sub, "sub_de.srt", "vid_sub_lang".to_string(), "de".to_string())
        .await
        .expect("put_subtitle_file failed");

    // Query with wrong language
    let result = cache
        .get_subtitle_by_language("vid_sub_lang", "ja")
        .await
        .expect("get failed");
    assert!(result.is_none(), "different language should return None");
}

// ---------------------------------------------------------------------------
// remove
// ---------------------------------------------------------------------------

#[tokio::test]
async fn remove_clears_entry() {
    let dir = tempfile::tempdir().expect("tempdir failed");
    let cache = DownloadCache::new(
        &yt_dlp::cache::config::CacheConfig::builder()
            .cache_dir(dir.path().to_path_buf())
            .persistent_backend(Some(yt_dlp::cache::PersistentBackendKind::Json))
            .build(),
        None,
    )
    .await
    .expect("cache creation failed");

    let src = dir.path().join("to_remove.mp4");
    tokio::fs::write(&src, b"content to remove").await.expect("write");

    let hash = DownloadCache::calculate_file_hash(&src).await.expect("hash");

    cache
        .put_file(&src, "to_remove.mp4", None, None)
        .await
        .expect("put_file failed");

    assert!(cache.get_by_hash(&hash).await.expect("get").is_some());

    cache.remove(&hash).await.expect("remove failed");
    assert!(cache.get_by_hash(&hash).await.expect("get after remove").is_none());
}

// ---------------------------------------------------------------------------
// clean
// ---------------------------------------------------------------------------

#[tokio::test]
async fn clean_does_not_error() {
    let dir = tempfile::tempdir().expect("tempdir failed");
    let cache = DownloadCache::new(
        &yt_dlp::cache::config::CacheConfig::builder()
            .cache_dir(dir.path().to_path_buf())
            .persistent_backend(Some(yt_dlp::cache::PersistentBackendKind::Json))
            .build(),
        None,
    )
    .await
    .expect("cache creation failed");

    let src = dir.path().join("clean_test.mp4");
    tokio::fs::write(&src, b"content for clean test").await.expect("write");

    cache
        .put_file(&src, "clean_test.mp4", None, None)
        .await
        .expect("put_file failed");

    cache.clean().await.expect("clean failed");
}

// ---------------------------------------------------------------------------
// The user's own file is never altered
// ---------------------------------------------------------------------------

const USER_CONTENT: &[u8] = b"a download the user wants to keep";

/// Builds a cache in `root/cache` for the given backend, with entries that expire after `ttl` seconds.
async fn cache_in(root: &Path, backend: PersistentBackendKind, ttl: Option<u64>) -> DownloadCache {
    let cache_dir = root.join("cache");
    tokio::fs::create_dir_all(&cache_dir).await.expect("create cache dir");
    let config = CacheConfig::builder()
        .cache_dir(cache_dir)
        .persistent_backend(Some(backend))
        .build();

    DownloadCache::new(&config, ttl).await.expect("cache creation failed")
}

/// Stores a user file, expires and cleans the entry, and checks the user file at every step.
async fn assert_user_file_survives(backend: PersistentBackendKind) {
    let dir = tempfile::tempdir().expect("tempdir failed");
    let cache = cache_in(dir.path(), backend, Some(1)).await;
    let src = dir.path().join("video.mp4");
    tokio::fs::write(&src, USER_CONTENT).await.expect("write");

    let stored = cache.put_file(&src, "video.mp4", None, None).await.expect("put_file");
    assert_ne!(stored, src, "the cache must keep its own copy");
    assert_eq!(tokio::fs::read(&src).await.expect("read source"), USER_CONTENT);

    let hash = DownloadCache::calculate_file_hash(&src).await.expect("hash");
    let (_, cached_path) = cache.get_by_hash(&hash).await.expect("get").expect("cache hit");
    assert_eq!(cached_path, stored);
    assert_eq!(tokio::fs::read(&cached_path).await.expect("read copy"), USER_CONTENT);

    tokio::time::sleep(Duration::from_millis(2100)).await;
    cache.clean().await.expect("clean");
    assert!(!stored.exists(), "the expired copy should be removed");
    assert_eq!(tokio::fs::read(&src).await.expect("read source"), USER_CONTENT);
}

#[tokio::test]
async fn json_cache_never_alters_the_user_file() {
    assert_user_file_survives(PersistentBackendKind::Json).await;
}

#[cfg(feature = "cache-redb")]
#[tokio::test]
async fn redb_cache_never_alters_the_user_file() {
    assert_user_file_survives(PersistentBackendKind::Redb).await;
}

/// Versions up to 2.11.2 stored the user's absolute path in `relative_path`.
#[tokio::test]
async fn legacy_entry_with_absolute_path_is_ignored_and_never_deleted() {
    let dir = tempfile::tempdir().expect("tempdir failed");
    let cache = cache_in(dir.path(), PersistentBackendKind::Json, None).await;
    let src = dir.path().join("video.mp4");
    tokio::fs::write(&src, USER_CONTENT).await.expect("write");
    cache.put_file(&src, "video.mp4", None, None).await.expect("put_file");
    let hash = DownloadCache::calculate_file_hash(&src).await.expect("hash");

    let meta_path = dir.path().join(format!("cache/files_meta/{hash}.json"));
    let raw = tokio::fs::read_to_string(&meta_path).await.expect("read metadata");
    let mut meta: serde_json::Value = serde_json::from_str(&raw).expect("parse metadata");
    meta["relative_path"] = src.to_string_lossy().into();
    tokio::fs::write(&meta_path, meta.to_string())
        .await
        .expect("write metadata");

    let reopened = cache_in(dir.path(), PersistentBackendKind::Json, None).await;
    assert!(reopened.get_by_hash(&hash).await.expect("get").is_none());
    reopened.remove(&hash).await.expect("remove");
    assert!(!meta_path.exists(), "the stale entry should be dropped");
    assert_eq!(tokio::fs::read(&src).await.expect("read source"), USER_CONTENT);
}

/// Two videos often share a format ID: a file replaced since then must not be served.
#[cfg(feature = "cache-memory")]
#[tokio::test]
async fn memory_cache_ignores_a_file_whose_content_changed() {
    use yt_dlp::cache::backend::FileBackend;
    use yt_dlp::cache::backend::memory::MokaFileCache;
    use yt_dlp::cache::video::CachedFile;

    let dir = tempfile::tempdir().expect("tempdir failed");
    let path = dir.path().join("video.mp4");
    std::fs::write(&path, b"first").unwrap();
    let cache = MokaFileCache::new(dir.path().to_path_buf(), None).await.unwrap();
    let file = CachedFile {
        id: "hash".to_string(),
        filename: "video.mp4".to_string(),
        relative_path: "video.mp4".to_string(),
        video_id: Some("id".to_string()),
        file_type: "format".to_string(),
        format_id: Some("137".to_string()),
        format_json: None,
        video_quality: None,
        audio_quality: None,
        video_codec: None,
        audio_codec: None,
        language_code: None,
        filesize: 5,
        mime_type: "video/mp4".to_string(),
        cached_at: yt_dlp::utils::current_timestamp(),
    };
    cache.put(file, &path).await.unwrap();
    assert!(cache.get_by_video_and_format("id", "137").await.unwrap().is_some());

    std::fs::write(&path, b"another video").unwrap();
    assert!(cache.get_by_video_and_format("id", "137").await.unwrap().is_none());
}
