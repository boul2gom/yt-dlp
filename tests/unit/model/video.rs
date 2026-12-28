use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use pretty_assertions::assert_eq;
use yt_dlp::model::Video;
use yt_dlp::model::format::FormatType;

use crate::common::fixtures;

// ============================== Video deserialization ==============================

#[test]
fn video_deserialize_from_fixture() {
    let video = fixtures::load_video_fixture();
    assert_eq!(video.id, "gXtp6C-3JKo");
    assert_eq!(video.title, "The scariest virus in History");
    assert_eq!(video.channel.as_deref(), Some("Micode"));
    assert!(video.tags.is_empty());
}

#[test]
fn video_has_correct_format_count() {
    let video = fixtures::load_video_fixture();
    assert_eq!(video.formats.len(), 10);
}

#[test]
fn video_formats_include_all_types() {
    let video = fixtures::load_video_fixture();

    let audio_count = video
        .formats
        .iter()
        .filter(|f| f.format_type() == FormatType::Audio)
        .count();
    let video_count = video
        .formats
        .iter()
        .filter(|f| f.format_type() == FormatType::Video)
        .count();
    let storyboard_count = video
        .formats
        .iter()
        .filter(|f| f.format_type() == FormatType::Storyboard)
        .count();

    assert_eq!(audio_count, 3);
    assert_eq!(video_count, 4);
    assert_eq!(storyboard_count, 1);
}

#[test]
fn video_chapters_loaded() {
    let video = fixtures::load_video_fixture();
    assert!(video.has_chapters());
    assert_eq!(video.get_chapters().len(), 5);
    assert_eq!(video.get_chapters()[0].title.as_deref(), Some("Introduction"));
}

#[test]
fn video_chapter_at_time() {
    let video = fixtures::load_video_fixture();
    let chapter = video.get_chapter_at_time(15.0).expect("Expected chapter");
    assert_eq!(chapter.title.as_deref(), Some("Introduction"));

    let chapter = video.get_chapter_at_time(300.0).expect("Expected chapter");
    assert_eq!(chapter.title.as_deref(), Some("How the virus works"));

    assert!(video.get_chapter_at_time(3000.0).is_none());
}

#[test]
fn video_heatmap_loaded() {
    let video = fixtures::load_video_fixture();
    let heatmap = video.get_heatmap().expect("Expected heatmap");
    assert_eq!(heatmap.points().len(), 5);
}

#[test]
fn video_heatmap_most_engaged() {
    let video = fixtures::load_video_fixture();
    let heatmap = video.get_heatmap().unwrap();
    let most = heatmap.most_engaged_segment().unwrap();
    assert!((most.value - 0.4601123901718956).abs() < 1e-10);
    assert!((most.start_time - 2457.18).abs() < 1e-10);
}

#[test]
fn video_heatmap_highly_engaged() {
    let video = fixtures::load_video_fixture();
    let heatmap = video.get_heatmap().unwrap();
    let segments = heatmap.get_highly_engaged_segments(0.4);
    assert_eq!(segments.len(), 2); // 0.4555 and 0.4601
}

#[test]
fn video_thumbnails_loaded() {
    let video = fixtures::load_video_fixture();
    assert_eq!(video.thumbnails.len(), 5);
}

#[test]
fn video_display() {
    let video = fixtures::load_video_fixture();
    let display = format!("{}", video);
    assert!(display.contains("gXtp6C-3JKo"));
    assert!(display.contains("The scariest virus in History"));
}

#[test]
fn video_hash_uses_identity_fields() {
    let v1 = fixtures::load_video_fixture();
    let mut v2 = fixtures::load_video_fixture();
    v2.view_count = Some(9999);

    let hash1 = {
        let mut h = DefaultHasher::new();
        v1.hash(&mut h);
        h.finish()
    };
    let hash2 = {
        let mut h = DefaultHasher::new();
        v2.hash(&mut h);
        h.finish()
    };
    // Hash should be the same because identity fields are the same
    assert_eq!(hash1, hash2);
}

// ============================== Live video fixture ==============================

#[test]
fn live_video_fixture_is_live() {
    let json = fixtures::load_json_string("live_video.json");
    let video: Video = serde_json::from_str(&json).expect("Failed to load live_video.json");

    assert_eq!(video.id, "Z-Nwo-ypKtM");
    assert_eq!(video.is_live, Some(true));
    assert!(video.duration.is_none(), "Live videos should not have a duration");
}

// ============================== Reel fixture ==============================

#[test]
fn reel_fixture_deserializes() {
    let video = fixtures::load_reel_fixture();
    assert_eq!(video.id, "DVWFcoHjsnI");
    assert_eq!(video.channel.as_deref(), Some("dustinmotors"));
    assert_eq!(video.formats.len(), 7);
    assert_eq!(video.duration, Some(12.0));
}

// ============================== Short video fixture ==============================

#[test]
fn short_video_fixture_is_short() {
    let video = fixtures::load_short_video_fixture();
    assert_eq!(video.id, "wBe97k57KxY");
    assert_eq!(video.media_type.as_deref(), Some("short"));
    assert_eq!(video.duration, Some(77.0));
    assert_eq!(video.channel.as_deref(), Some("Underscore_"));
}

// ============================== Twitch live fixture ==============================

#[test]
fn twitch_live_fixture_is_live() {
    let video = fixtures::load_twitch_live_fixture();
    assert_eq!(video.id, "316138848867");
    assert_eq!(video.is_live, Some(true));
    assert!(video.duration.is_none());
    assert_eq!(video.uploader.as_deref(), Some("samueletienne"));
}

// ============================== Video helper methods ==============================

#[test]
fn video_has_chapters_method() {
    let video = fixtures::load_video_fixture();
    assert!(video.has_chapters());
}

#[test]
fn video_get_chapters() {
    let video = fixtures::load_video_fixture();
    let chapters = video.get_chapters();
    assert!(!chapters.is_empty());
}

#[test]
fn video_has_heatmap() {
    let video = fixtures::load_video_fixture();
    assert!(video.get_heatmap().is_some());
}

// ============================== has_drm ==============================

#[test]
fn format_has_drm_none() {
    let video = fixtures::load_video_fixture();
    use yt_dlp::model::DrmStatus;
    // Regular formats should not have DRM
    for format in &video.formats {
        assert!(format.has_drm.is_none() || format.has_drm == Some(DrmStatus::No));
    }
}

#[test]
fn drm_video_fixture_has_drm_formats() {
    use yt_dlp::model::DrmStatus;
    let json = fixtures::load_json_string("drm_video.json");
    let video: Video = serde_json::from_str(&json).expect("Failed to load drm_video.json");

    let drm_formats: Vec<_> = video
        .formats
        .iter()
        .filter(|f| f.has_drm.is_some() && f.has_drm != Some(DrmStatus::No))
        .collect();
    assert!(!drm_formats.is_empty(), "DRM fixture should have DRM-protected formats");
}

// ============================== Serde round-trip ==============================

#[test]
fn video_serde_round_trip() {
    let original = fixtures::load_video_fixture();
    let serialized = serde_json::to_string(&original).expect("Serialize failed");
    let deserialized: Video = serde_json::from_str(&serialized).expect("Deserialize failed");

    assert_eq!(original.id, deserialized.id);
    assert_eq!(original.title, deserialized.title);
    assert_eq!(original.channel, deserialized.channel);
    assert_eq!(original.formats.len(), deserialized.formats.len());
    assert_eq!(original.tags, deserialized.tags);
    assert_eq!(original.chapters.len(), deserialized.chapters.len());
}

// ============================== available_at ==============================

#[test]
fn video_required_available_at_computes_max() {
    let mut video = fixtures::load_video_fixture();
    for f in &mut video.formats {
        f.available_at = None;
    }
    assert_eq!(video.required_available_at(), None);

    video.available_at = Some(100);
    assert_eq!(video.required_available_at(), Some(100));

    // formats[0] is storyboard and should be ignored
    video.formats[0].available_at = Some(999);
    // formats[1] and formats[2] are video/audio formats
    video.formats[1].available_at = Some(150);
    video.formats[2].available_at = Some(120);
    assert_eq!(video.required_available_at(), Some(150));
}

#[test]
fn video_are_format_urls_fresh_with_future_available_at() {
    let mut video = fixtures::load_video_fixture();
    for f in &mut video.formats {
        f.available_at = None;
    }
    let now = yt_dlp::utils::current_timestamp();

    // When available_at is in the future (e.g. pre-roll ad delay), it is fresh
    video.formats[1].available_at = Some(now + 10);
    assert!(video.are_format_urls_fresh());

    // When available_at is ancient (> 6 hours ago), it is considered expired
    video.formats[1].available_at = Some(now - 7 * 3600);
    assert!(!video.are_format_urls_fresh());
}

// ============================== Sites other than YouTube ==============================

#[test]
fn video_with_floats_nulls_and_malformed_items_is_usable() {
    let mut json: serde_json::Value = serde_json::from_str(&fixtures::load_json_string("video.json")).unwrap();
    let expected_formats = json["formats"].as_array().unwrap().len();
    json["duration"] = 12.5.into();
    json["timestamp"] = 1_700_000_000.0.into();
    json["release_timestamp"] = 1_700_000_001.0.into();
    json["formats"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!({"format_id": 1}));
    json["formats"][0]["downloader_options"] = serde_json::json!({"ffmpeg_args": ["-re"]});
    json["formats"][1]["fragments"] = serde_json::json!([{"path": "init.mp4"}, {"path": "1.m4s", "duration": 5.0}]);
    json["thumbnails"] = serde_json::json!([{"id": "0", "url": "https://example.com/t.jpg"}, {"id": "no-url"}]);
    json["subtitles"] = serde_json::json!({"en": [{"ext": "srt", "data": "inline"}, {"ext": "vtt", "url": "https://example.com/s"}, {"url": "no-ext"}]});
    for key in ["tags", "categories", "automatic_captions", "chapters", "age_limit"] {
        json[key] = serde_json::Value::Null;
    }

    let video: Video = serde_json::from_value(json).expect("the video should be readable");

    assert_eq!(video.duration, Some(12.5));
    assert_eq!(video.upload_date, Some(1_700_000_000));
    assert_eq!(video.release_timestamp, Some(1_700_000_001));
    assert_eq!(video.formats.len(), expected_formats);
    assert_eq!(video.thumbnails.len(), 1);
    assert_eq!(video.subtitles["en"].len(), 2);
    assert_eq!(video.subtitles["en"][0].data.as_deref(), Some("inline"));
}

// ============================== Optional details ==============================

fn video_with(details: serde_json::Value) -> Video {
    let mut json: serde_json::Value = serde_json::from_str(&fixtures::load_json_string("generic_video.json")).unwrap();
    let details = details.as_object().unwrap().clone();
    json.as_object_mut().unwrap().extend(details);
    serde_json::from_value(json).unwrap()
}

#[test]
fn details_the_site_does_not_give_are_absent() {
    let absent = video_with(serde_json::json!({}));
    let null =
        video_with(serde_json::json!({"artists": null, "album": null, "episode_number": null, "comments": null}));
    for video in [absent, null] {
        assert_eq!(video.music_info, Default::default());
        assert_eq!(video.series_info, Default::default());
        assert!(video.comments.is_empty());
        assert_eq!(video.license, None);
    }
}

#[test]
fn details_of_music_series_and_comments_are_read() {
    let video = video_with(serde_json::json!({
        "artists": ["Alice", "Bob"], "album": "First Album", "track_number": 3,
        "series": "The Show", "season_number": 2, "episode": "Pilot",
        "license": "CC-BY", "upload_date": "20261228",
        "comments": [{"id": "c1", "parent": "root", "text": "Nice", "is_pinned": true}],
    }));
    assert_eq!(video.music_info.artists, ["Alice", "Bob"]);
    assert_eq!(video.music_info.album.as_deref(), Some("First Album"));
    assert_eq!(video.music_info.track_number, Some(3));
    assert_eq!(video.series_info.series.as_deref(), Some("The Show"));
    assert_eq!(video.series_info.season_number, Some(2));
    assert_eq!(video.series_info.episode.as_deref(), Some("Pilot"));
    assert_eq!(video.license.as_deref(), Some("CC-BY"));
    assert_eq!(video.upload_day.as_deref(), Some("20261228"));
    assert_eq!(video.comments[0].text.as_deref(), Some("Nice"));
    assert_eq!(video.comments[0].is_pinned, Some(true));

    // The cache stores the video as JSON
    let stored = serde_json::to_string(&video).unwrap();
    assert_eq!(serde_json::from_str::<Video>(&stored).unwrap(), video);
}

#[test]
fn a_detail_of_an_unexpected_type_does_not_fail_the_video() {
    let video = video_with(serde_json::json!({
        "artists": "Alice", "view_count": "many", "average_rating": {},
        "episode_number": 4.0, "episode_id": 1234, "comments": "closed",
    }));
    assert!(video.music_info.artists.is_empty());
    assert_eq!(video.view_count, None);
    assert_eq!(video.average_rating, None);
    assert!(video.comments.is_empty());
    // A number written another way is kept
    assert_eq!(video.series_info.episode_number, Some(4));
    assert_eq!(video.series_info.episode_id.as_deref(), Some("1234"));
}
