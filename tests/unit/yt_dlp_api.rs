//! Compares the crate with what the latest yt-dlp offers.
//!
//! `tests/fixtures/json/yt-dlp-api.json` is written by `scripts/sync_yt_dlp_api.py`, every night in CI.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use yt_dlp::model::caption::Subtitle;
use yt_dlp::model::chapter::Chapter;
use yt_dlp::model::heatmap::HeatmapPoint;
use yt_dlp::model::thumbnail::Thumbnail;

use crate::common::fixtures::{load_json_string, load_playlist_fixture, load_video_fixture};

#[derive(Deserialize)]
struct Api {
    options: BTreeSet<String>,
    youtube_clients: BTreeSet<String>,
    fields: BTreeMap<String, BTreeSet<String>>,
}

/// The documented fields that the crate leaves out on purpose, as `<list>.<field>`.
/// To support one of them, add it to its struct in `src/model` and remove it from here.
const IGNORED_FIELDS: &[&str] = &[
    // Comments are not modelled
    "video.comments",
    // Music
    "video.album",
    "video.album_artist",
    "video.album_artists",
    "video.album_type",
    "video.artist",
    "video.artists",
    "video.composer",
    "video.composers",
    "video.disc_number",
    "video.genre",
    "video.genres",
    "video.track",
    "video.track_id",
    "video.track_number",
    // Series and podcasts
    "video.chapter",
    "video.chapter_id",
    "video.chapter_number",
    "video.episode",
    "video.episode_id",
    "video.episode_number",
    "video.season",
    "video.season_id",
    "video.season_number",
    "video.series",
    "video.series_id",
    // Other details of the video
    "video.alt_title",
    "video.average_rating",
    "video.cast",
    "video.creator",
    "video.creators",
    "video.direct",
    "video.dislike_count",
    "video.display_id",
    "video.license",
    "video.location",
    "video.modified_date",
    "video.modified_timestamp",
    "video.release_date",
    "video.repost_count",
    "video.save_count",
    // Parts of a video asked for in its URL
    "video.end_time",
    "video.section_end",
    "video.section_start",
    "video.start_time",
    // `Video::upload_date` is read from `timestamp`, which is more precise
    "video.upload_date",
    // Only in `Video` with the live features
    "video.concurrent_view_count",
    // Used by the downloaders of yt-dlp, which the crate replaces
    "formats.extra_param_to_key_url",
    "formats.extra_param_to_segment_url",
    "formats.fragment_base_url",
    "formats.hls_aes",
    "formats.hls_media_playlist_data",
    "formats.impersonate",
    "formats.is_dash_periods",
    "formats.is_from_start",
    "formats.manifest_stream_number",
    "formats.no_resume",
    "formats.preference",
    "formats.request_data",
    "formats.stretched_ratio",
    "subtitles.data",
    "subtitles.http_headers",
    "subtitles.impersonate",
    "thumbnails.ext",
    "thumbnails.filesize",
    "thumbnails.http_headers",
];

fn api() -> Api {
    serde_json::from_str(&load_json_string("yt-dlp-api.json")).unwrap()
}

/// The lines of code of a file or folder of `src`, without the comments.
fn code_lines(path: &Path) -> Vec<String> {
    if path.is_dir() {
        let entries = fs::read_dir(path).unwrap();
        return entries.flat_map(|entry| code_lines(&entry.unwrap().path())).collect();
    }
    if path.extension().is_none_or(|extension| extension != "rs") {
        return Vec::new();
    }
    let code = fs::read_to_string(path).unwrap();
    code.lines()
        .filter(|line| !line.trim_start().starts_with("//"))
        .map(str::to_string)
        .collect()
}

/// The JSON names of the fields of a struct.
fn names(value: impl Serialize) -> BTreeSet<String> {
    let Value::Object(object) = serde_json::to_value(value).unwrap() else {
        panic!("not a struct");
    };
    object.into_iter().map(|(name, _)| name).collect()
}

fn names_of<T: Serialize + DeserializeOwned>(minimal: Value) -> BTreeSet<String> {
    names(serde_json::from_value::<T>(minimal).unwrap())
}

#[test]
fn every_option_sent_exists_in_yt_dlp() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let is_name = |c: &char| c.is_ascii_alphanumeric() || *c == '-';
    let sent: BTreeSet<String> = code_lines(&src)
        .iter()
        .flat_map(|line| line.split("\"--").skip(1))
        .map(|rest| rest.chars().take_while(is_name).collect::<String>())
        .filter(|name| !name.is_empty())
        .map(|name| format!("--{name}"))
        .collect();
    assert!(
        sent.contains("--dump-single-json"),
        "options not found in src: {sent:?}"
    );

    let known = api().options;
    let unknown: Vec<_> = sent.difference(&known).collect();
    assert!(unknown.is_empty(), "yt-dlp has no such option any more: {unknown:?}");
}

#[test]
fn every_player_client_exists_in_yt_dlp() {
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/extractor/youtube.rs");
    let sent: BTreeSet<String> = code_lines(&file)
        .iter()
        .filter(|line| line.trim_start().starts_with("PlayerClient::"))
        .filter_map(|line| line.split('"').nth(1).map(str::to_string))
        .collect();
    assert!(sent.contains("web"), "clients not found in PlayerClient: {sent:?}");

    let known = api().youtube_clients;
    let unknown: Vec<_> = sent.difference(&known).collect();
    assert!(
        unknown.is_empty(),
        "yt-dlp has no such YouTube client any more: {unknown:?}"
    );
}

#[test]
fn every_documented_field_is_supported_or_ignored() {
    let video = load_video_fixture();
    let format = names(&video.formats[0]);
    // yt-dlp copies the fields of the chosen format to the video, and playlists share the same list
    let mut all_video = names(&video);
    all_video.extend(names(load_playlist_fixture()));
    all_video.extend(format.iter().cloned());

    let supported = BTreeMap::from([
        ("video", all_video),
        ("formats", format),
        ("thumbnails", names_of::<Thumbnail>(json!({"id": "0", "url": ""}))),
        ("subtitles", names_of::<Subtitle>(json!({"ext": "vtt", "url": ""}))),
        (
            "chapters",
            names_of::<Chapter>(json!({"start_time": 0.0, "end_time": 1.0})),
        ),
        (
            "heatmap",
            names_of::<HeatmapPoint>(json!({"start_time": 0.0, "end_time": 1.0, "value": 0.0})),
        ),
    ]);

    let mut missing = Vec::new();
    for (list, fields) in api().fields {
        // The content of a field that is ignored as a whole
        if IGNORED_FIELDS.contains(&format!("video.{list}").as_str()) {
            continue;
        }
        let known = supported.get(list.as_str());
        for field in fields {
            let name = format!("{list}.{field}");
            let is_known = known.is_some_and(|known| known.contains(&field));
            if !is_known && !IGNORED_FIELDS.contains(&name.as_str()) {
                missing.push(name);
            }
        }
    }
    assert!(
        missing.is_empty(),
        "new yt-dlp fields: add them to src/model, or to IGNORED_FIELDS: {missing:#?}"
    );
}
