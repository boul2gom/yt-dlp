//! Tests of the media pipeline with the real ffmpeg, on generated media.

use std::path::Path;
use std::process::Command;

use serde_json::{Value, json};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer};
use yt_dlp::Downloader;
use yt_dlp::client::deps::Libraries;
use yt_dlp::download::PartialRange;
use yt_dlp::download::config::postprocess::{PostProcessConfig, Resolution};
use yt_dlp::model::Video;

use crate::common::fixtures;
use crate::common::server::serve_ranges;

const FRAGMENTED: &str = "-movflags +dash+global_sidx+default_base_moof+frag_keyframe";
const VIDEO: &str = "-f lavfi -i testsrc=size=160x120:rate=25:duration=40";
const AUDIO: &str = "-f lavfi -i sine=duration=40";

/// Runs ffmpeg and returns whether it succeeded, with what it printed.
fn ffmpeg(args: &str) -> (bool, String) {
    let output = Command::new("ffmpeg")
        .args(args.split_whitespace())
        .output()
        .expect("these tests need ffmpeg in the PATH");
    (
        output.status.success(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

/// Generates a media file.
fn generate(dir: &Path, name: &str, args: &str) -> Vec<u8> {
    let file = dir.join(name);
    let (is_ok, log) = ffmpeg(&format!("-nostdin -v error -y {args} {}", file.display()));
    assert!(is_ok, "generating {name}: {log}");
    std::fs::read(file).unwrap()
}

/// What ffmpeg says about a file. It always fails, for want of an output.
fn describe(file: &Path) -> String {
    ffmpeg(&format!("-nostdin -hide_banner -i {}", file.display())).1
}

/// Codec of each audio or video stream. MP4 files also hold their chapters in a data stream.
fn codecs(file: &Path) -> Vec<String> {
    let description = describe(file);
    let streams = description.lines().filter(|line| line.trim().starts_with("Stream #"));
    streams
        .filter_map(|line| line.split_once("Video: ").or(line.split_once("Audio: ")))
        .map(|(_, codec)| codec.split([' ', ',']).next().unwrap().to_string())
        .collect()
}

/// Values of the `title` tags: file first, then chapters.
fn titles(file: &Path) -> Vec<String> {
    let description = describe(file);
    let tags = description.lines().filter_map(|line| line.split_once(" : "));
    tags.filter(|(name, _)| name.trim() == "title")
        .map(|(_, value)| value.to_string())
        .collect()
}

/// Duration in seconds.
fn duration(file: &Path) -> f64 {
    let description = describe(file);
    let time = description
        .split_once("Duration: ")
        .unwrap()
        .1
        .split_once(',')
        .unwrap()
        .0;
    time.split(':')
        .fold(0.0, |total, part| total * 60.0 + part.parse::<f64>().unwrap())
}

/// Decodes the whole file: fails if it is damaged.
fn decode(file: &Path) {
    let (is_ok, log) = ffmpeg(&format!("-nostdin -v error -xerror -i {} -f null -", file.display()));
    assert!(is_ok && log.is_empty(), "{}: {log}", file.display());
}

struct Site {
    server: MockServer,
    dir: tempfile::TempDir,
    downloader: Downloader,
    formats: Vec<Value>,
}

impl Site {
    async fn new() -> Self {
        let dir = fixtures::temp_test_dir();
        let output = dir.path().join("output");
        std::fs::create_dir_all(&output).unwrap();
        let libraries = Libraries::new("yt-dlp".into(), "ffmpeg".into());
        Self {
            server: MockServer::start().await,
            downloader: Downloader::builder(libraries, output).build().await.unwrap(),
            dir,
            formats: Vec::new(),
        }
    }

    /// Generates a media file and offers it as a format of the video.
    async fn offer(&mut self, name: &str, args: &str, (vcodec, acodec): (&str, &str)) -> usize {
        let body = generate(self.dir.path(), name, args);
        let size = body.len();
        Mock::given(method("GET"))
            .and(path(format!("/{name}")))
            .respond_with(serve_ranges(body))
            .mount(&self.server)
            .await;
        self.formats.push(json!({
            "format": name,
            "format_id": name,
            "url": format!("{}/{name}", self.server.uri()),
            "ext": name.rsplit('.').next(),
            "protocol": "https",
            "vcodec": vcodec,
            "acodec": acodec,
            "height": if vcodec == "none" { Value::Null } else { json!(120) },
            "http_headers": {},
        }));
        size
    }

    fn video(&self) -> Video {
        let mut json: Value = serde_json::from_str(&fixtures::load_json_string("video.json")).unwrap();
        json["formats"] = json!(self.formats);
        json["title"] = json!("A title");
        json["chapters"] = json!([
            {"start_time": 0.0, "end_time": 17.0, "title": "One"},
            {"start_time": 17.0, "end_time": 40.0, "title": "Two"},
        ]);
        serde_json::from_value(json).unwrap()
    }

    fn output(&self, name: &str) -> std::path::PathBuf {
        self.dir.path().join("output").join(name)
    }

    /// Names of the files in the output directory.
    fn outputs(&self) -> Vec<String> {
        let entries = std::fs::read_dir(self.dir.path().join("output")).unwrap();
        let mut names: Vec<String> = entries
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    async fn bytes_sent(&self, name: &str) -> usize {
        let requests = self.server.received_requests().await.unwrap();
        let ranges = requests
            .iter()
            .filter(|request| request.url.path() == format!("/{name}"));
        ranges
            .map(|request| {
                let range = request.headers["range"].to_str().unwrap();
                let (start, end) = range.strip_prefix("bytes=").unwrap().split_once('-').unwrap();
                end.parse::<usize>().unwrap() - start.parse::<usize>().unwrap() + 1
            })
            .sum()
    }

    async fn offer_mp4(&mut self) {
        let video = format!("{VIDEO} -c:v libx264 -g 125 -keyint_min 125 -sc_threshold 0 {FRAGMENTED}");
        self.offer("v.mp4", &video, ("avc1", "none")).await;
        let audio = format!("{AUDIO} -c:a aac -frag_duration 5000000 {FRAGMENTED}");
        self.offer("a.m4a", &audio, ("none", "mp4a.40.2")).await;
    }
}

fn assert_clip(file: &Path, expected: f64) {
    decode(file);
    let actual = duration(file);
    assert!((actual - expected).abs() < 0.3, "{actual} s instead of {expected} s");
    assert_eq!(codecs(file).len(), 2);
}

#[tokio::test]
async fn clip_of_fragmented_mp4_has_the_requested_length() {
    let mut site = Site::new().await;
    site.offer_mp4().await;

    let range = PartialRange::time_range(17.0, 24.0).unwrap();
    let clip = site
        .downloader
        .download_video_partial(&site.video(), &range, "clip.mp4")
        .await
        .unwrap();

    assert_clip(&clip, 7.0);
    assert_eq!(site.outputs(), ["clip.mp4"], "temporary files left behind");
}

#[tokio::test]
async fn clip_only_transfers_the_bytes_it_needs() {
    let mut site = Site::new().await;
    // Noise: a large file, of which the probe is a small part
    let noise = "-f lavfi -i nullsrc=size=320x240:rate=25:duration=40,geq=random(1)*255:128:128";
    let video = format!("{noise} -c:v libx264 -preset ultrafast -b:v 2M -g 25 {FRAGMENTED}");
    let size = site.offer("v.mp4", &video, ("avc1", "none")).await;

    let clip = site
        .downloader
        .download(&site.video(), "clip.mp4")
        .time_range(20.0, 22.0)
        .unwrap()
        .execute()
        .await
        .unwrap();

    decode(&clip);
    let sent = site.bytes_sent("v.mp4").await;
    assert!(sent < size / 4, "{sent} bytes out of {size}");
}

#[tokio::test]
async fn clip_of_webm_in_mp4_has_the_requested_length() {
    let mut site = Site::new().await;
    let video = format!("{VIDEO} -c:v libvpx-vp9 -deadline realtime -cpu-used 8 -g 125 -cues_to_front 1");
    site.offer("v.webm", &video, ("vp9", "none")).await;
    let audio = format!("{AUDIO} -c:a libopus -cues_to_front 1");
    site.offer("a.webm", &audio, ("none", "opus")).await;

    let video = site.video();
    let clip = site.downloader.download(&video, "clip.mp4").chapter(0).execute().await;
    assert_clip(&clip.unwrap(), 17.0);
}

#[tokio::test]
async fn clip_of_unfragmented_mp4_is_cut_from_the_whole_file() {
    let mut site = Site::new().await;
    let args = format!("{VIDEO} {AUDIO} -c:v libx264 -g 125 -c:a aac -movflags +faststart");
    site.offer("both.mp4", &args, ("avc1", "mp4a.40.2")).await;

    let video = site.video();
    let builder = site.downloader.download(&video, "clip.mp4").time_range(17.0, 24.0);
    assert_clip(&builder.unwrap().execute().await.unwrap(), 7.0);
}

#[tokio::test]
async fn clip_of_audio_has_the_requested_length() {
    let mut site = Site::new().await;
    site.offer_mp4().await;

    let video = site.video();
    for name in ["clip.mp3", "clip.m4a", "clip.opus", "clip.flac", "clip.wav"] {
        let builder = site.downloader.download(&video, name).time_range(17.0, 24.0).unwrap();
        let clip = builder.execute().await.unwrap();
        decode(&clip);
        assert!((duration(&clip) - 7.0).abs() < 0.1, "{name}: {} s", duration(&clip));
    }
}

#[tokio::test]
async fn combined_file_holds_title_and_chapters() {
    let mut site = Site::new().await;
    site.offer_mp4().await;

    let output = site
        .downloader
        .download(&site.video(), "full.mp4")
        .execute()
        .await
        .unwrap();

    assert_clip(&output, 40.0);
    assert_eq!(titles(&output), ["A title", "One", "Two"]);
}

#[tokio::test]
async fn site_without_separate_streams_can_be_downloaded() {
    let mut site = Site::new().await;
    let args = format!("{VIDEO} {AUDIO} -c:v libx264 -c:a aac -movflags +faststart");
    site.offer("both.mp4", &args, ("avc1", "mp4a.40.2")).await;
    let video = site.video();

    let output = site.downloader.download_video(&video, "full.mp4").await.unwrap();
    assert_clip(&output, 40.0);

    let output = site.downloader.download(&video, "sound.mp3").execute().await.unwrap();
    assert_eq!(codecs(&output), ["mp3"]);
}

#[tokio::test]
async fn silent_video_can_be_downloaded() {
    let mut site = Site::new().await;
    site.offer("v.mp4", &format!("{VIDEO} -c:v libx264"), ("avc1", "none"))
        .await;

    let output = site
        .downloader
        .download_video(&site.video(), "silent.mp4")
        .await
        .unwrap();

    assert_eq!(codecs(&output), ["h264"]);
}

#[tokio::test]
async fn sound_is_re_encoded_only_for_containers_that_refuse_it() {
    let mut site = Site::new().await;
    let video = format!("{VIDEO} -c:v libvpx-vp9 -deadline realtime -cpu-used 8");
    site.offer("v.webm", &video, ("vp9", "none")).await;
    site.offer("a.m4a", &format!("{AUDIO} -c:a aac"), ("none", "mp4a.40.2"))
        .await;
    let video = site.video();

    for (name, codec) in [("x.webm", "opus"), ("x.mkv", "aac"), ("x.mp4", "aac")] {
        let output = site.downloader.download_video(&video, name).await.unwrap();
        assert_eq!(codecs(&output), ["vp9", codec], "{name}");
    }
    let output = site.downloader.download(&video, "x.alac").execute().await.unwrap();
    assert_eq!(codecs(&output), ["alac"]);
}

#[tokio::test]
async fn combining_elsewhere_spares_a_file_of_the_same_name() {
    let mut site = Site::new().await;
    site.offer_mp4().await;
    let video = site.video();
    let unrelated = site.output("same.mp4");
    std::fs::write(&unrelated, "precious").unwrap();

    let elsewhere = site.dir.path().join("elsewhere/same.mp4");
    let (image, sound) = (&video.formats[0], &video.formats[1]);
    site.downloader
        .download_and_combine_formats(image, sound, &elsewhere)
        .await
        .unwrap();

    assert_clip(&elsewhere, 40.0);
    assert_eq!(std::fs::read(unrelated).unwrap(), b"precious");
    assert_eq!(site.outputs(), ["same.mp4"]);
}

#[tokio::test]
async fn failed_combination_keeps_the_existing_file_and_leaves_no_other() {
    let mut site = Site::new().await;
    site.offer("v.mp4", &format!("{VIDEO} -c:v libx264"), ("avc1", "none"))
        .await;
    std::fs::write(site.output("x.webm"), "previous").unwrap();

    // H.264 is not allowed in WebM
    let result = site.downloader.download_video(&site.video(), "x.webm").await;

    assert!(result.is_err());
    assert_eq!(std::fs::read(site.output("x.webm")).unwrap(), b"previous");
    assert_eq!(site.outputs(), ["x.webm"]);
}

#[tokio::test]
async fn chapters_are_split_into_playable_files() {
    let mut site = Site::new().await;
    site.offer_mp4().await;

    let output = site.output("chapters");
    let files = site.downloader.split_by_chapters(&site.video(), &output).await.unwrap();

    assert_eq!(files, [output.join("01_One.mp4"), output.join("02_Two.mp4")]);
    assert_clip(&files[0], 17.0);
    assert_clip(&files[1], 23.0);
    assert_eq!(std::fs::read_dir(output).unwrap().count(), 2);
}

#[tokio::test]
async fn webp_thumbnail_is_embedded_as_a_readable_image() {
    let mut site = Site::new().await;
    site.offer_mp4().await;
    let video = site.video();
    let thumbnail = fixtures::media_fixture("thumb.webp");

    for name in ["x.mp4", "x.mkv", "x.mp3", "x.m4a", "x.flac", "x.wav", "x.opus"] {
        let file = site.downloader.download(&video, name).execute().await.unwrap();
        site.downloader.embed_thumbnail_file(&file, &thumbnail).await.unwrap();

        let codecs = codecs(&file);
        assert!(codecs.contains(&"mjpeg".to_string()), "{name}: {codecs:?}");
    }
    let refused = site.dir.path().join("x.avi");
    std::fs::write(&refused, "").unwrap();
    assert!(
        site.downloader
            .embed_thumbnail_file(&refused, &thumbnail)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn special_characters_of_titles_are_kept() {
    let mut site = Site::new().await;
    site.offer_mp4().await;
    let mut video = site.video();
    video.title = r"a=b; #c \ d".to_string();
    video.chapters.truncate(1);
    video.chapters[0].title = Some("x=y; #z".to_string());

    let output = site.downloader.download_video(&video, "x.mp4").await.unwrap();

    assert_eq!(titles(&output), [r"a=b; #c \ d", "x=y; #z"]);
}

#[tokio::test]
async fn post_processing_can_replace_its_input() {
    let site = Site::new().await;
    let file = site.output("x.mp4");
    generate(
        &site.dir.path().join("output"),
        "x.mp4",
        &format!("{VIDEO} -c:v libx264 -t 2"),
    );

    let config = PostProcessConfig::new().with_resolution(Resolution::Custom { width: 80, height: 60 });
    site.downloader.postprocess_video(&file, "x.mp4", config).await.unwrap();

    decode(&file);
    assert!(describe(&file).contains("80x60"));
}

#[tokio::test]
async fn long_chapters_of_mp4_keep_their_times() {
    let mut site = Site::new().await;
    let video = "-f lavfi -i testsrc=size=32x32:rate=1:duration=900 -c:v libx264 -video_track_timescale 15360";
    site.offer("v.mp4", video, ("avc1", "none")).await;
    let audio = "-f lavfi -i anullsrc=r=44100:cl=mono:d=900 -c:a aac";
    site.offer("a.m4a", audio, ("none", "mp4a.40.2")).await;
    let mut video = site.video();
    let times = [0, 26, 248, 359, 483, 550, 643, 748, 817, 900];
    let chapters = times
        .windows(2)
        .map(|time| json!({"start_time": time[0], "end_time": time[1], "title": "x"}));
    video.chapters = serde_json::from_value(chapters.collect()).unwrap();

    let file = site.downloader.download_video(&video, "x.mp4").await.unwrap();
    // Copies the chapters in turn
    let config = PostProcessConfig::new().with_framerate(1);
    let processed = site.downloader.postprocess_video(&file, "y.mp4", config).await.unwrap();

    for file in [file, processed] {
        let description = describe(&file);
        for start in &times[..9] {
            assert!(
                description.contains(&format!(": start {start}.000000")),
                "{start}: {description}"
            );
        }
    }
}

#[tokio::test]
async fn audio_stream_is_converted_to_the_requested_file_type() {
    let mut site = Site::new().await;
    site.offer_mp4().await;
    let video = site.video();

    let sound = site.downloader.download_audio_stream(&video, "x.mp3").await.unwrap();
    let built = site
        .downloader
        .download(&video, "y.mp3")
        .execute_audio_stream()
        .await
        .unwrap();
    for file in [sound, built] {
        assert_eq!(codecs(&file), ["mp3"]);
        decode(&file);
    }

    let untouched = site.downloader.download_audio_stream(&video, "x.m4a").await.unwrap();
    assert_eq!(codecs(&untouched), ["aac"]);
}

#[tokio::test]
async fn tagging_a_file_that_is_not_mp3_leaves_it_intact() {
    let mut site = Site::new().await;
    site.offer_mp4().await;
    let video = site.video();
    let file = site
        .downloader
        .download_format(&video.formats[1], "x.mp3")
        .await
        .unwrap();

    let result = yt_dlp::metadata::MetadataManager::new()
        .add_metadata(&file, &video)
        .await;

    assert!(result.is_err());
    decode(&file);
}

impl Site {
    /// Offers an HLS stream of four segments, and serves only the first ones.
    async fn offer_hls(&mut self, served_segments: usize) {
        let folder = self.dir.path().join("hls");
        std::fs::create_dir_all(&folder).unwrap();
        let args = format!(
            "-nostdin -v error {VIDEO} {AUDIO} -c:v libx264 -g 250 -keyint_min 250 -sc_threshold 0 -c:a aac \
             -f hls -hls_time 10 -hls_list_size 0 -hls_segment_filename {0}/s%d.ts {0}/list.m3u8",
            folder.display()
        );
        let (is_ok, log) = ffmpeg(&args);
        assert!(is_ok, "generating HLS: {log}");

        let segments = (0..served_segments).map(|index| format!("s{index}.ts"));
        for name in segments.chain(["list.m3u8".to_string()]) {
            Mock::given(method("GET"))
                .and(path(format!("/hls/{name}")))
                .respond_with(serve_ranges(std::fs::read(folder.join(&name)).unwrap()))
                .mount(&self.server)
                .await;
        }
        self.formats.push(json!({
            "format": "hls", "format_id": "hls", "ext": "mp4", "protocol": "m3u8_native",
            "url": format!("{}/hls/list.m3u8", self.server.uri()),
            "manifest_url": format!("{}/hls/master.m3u8", self.server.uri()),
            "vcodec": "avc1", "acodec": "mp4a.40.2", "height": 240, "http_headers": {"Referer": "https://example.com"},
        }));
    }
}

#[tokio::test]
async fn site_that_only_offers_hls_is_downloaded() {
    let mut site = Site::new().await;
    site.offer_hls(4).await;
    let video = site.video();

    let file = site.downloader.download_video(&video, "x.mp4").await.unwrap();
    decode(&file);
    assert_eq!(duration(&file).round(), 40.0);
    assert_eq!(codecs(&file), ["h264", "aac"]);

    let sound = site
        .downloader
        .download(&video, "x.mp3")
        .audio_only()
        .execute()
        .await
        .unwrap();
    assert_eq!(codecs(&sound), ["mp3"]);
    assert_eq!(site.outputs(), ["x.mp3", "x.mp4"], "temporary files left behind");

    let requests = site.server.received_requests().await.unwrap();
    assert!(requests.iter().all(|request| request.headers.contains_key("referer")));
}

#[tokio::test]
async fn hls_stream_with_a_missing_segment_is_an_error() {
    let mut site = Site::new().await;
    site.offer_hls(2).await;

    let result = site.downloader.download_video(&site.video(), "x.mp4").await;

    assert!(result.is_err(), "half of the video is missing");
    assert!(site.outputs().is_empty(), "{:?}", site.outputs());
}

#[tokio::test]
async fn file_of_unknown_codecs_is_downloaded() {
    let mut site = Site::new().await;
    let media = format!("{VIDEO} {AUDIO} -c:v libx264 -c:a aac");
    site.offer("v.mp4", &media, ("none", "none")).await;
    // What yt-dlp gives when the site does not tell the codecs
    let format = site.formats[0].as_object_mut().unwrap();
    format.insert("vcodec".to_string(), Value::Null);
    format.remove("acodec");
    format.insert("video_ext".to_string(), json!("mp4"));
    format.insert("audio_ext".to_string(), json!("none"));
    let video = site.video();

    let file = site.downloader.download_video(&video, "x.mp4").await.unwrap();
    decode(&file);
    assert_eq!(codecs(&file), ["h264", "aac"]);

    let sound = site
        .downloader
        .download(&video, "x.mp3")
        .audio_only()
        .execute()
        .await
        .unwrap();
    assert_eq!(codecs(&sound), ["mp3"]);
}

/// The URLs of a whole YouTube answer are sometimes refused: a new answer gives working ones.
#[cfg(unix)]
#[tokio::test]
async fn refused_urls_are_asked_again() {
    let mut site = Site::new().await;
    site.offer_mp4().await;
    let fresh = serde_json::to_string(&site.video()).unwrap();
    std::fs::write(site.dir.path().join("fresh.json"), fresh).unwrap();
    let answer = format!(
        "echo call >> '{0}/calls'; cat '{0}/fresh.json'",
        site.dir.path().display()
    );
    let ytdlp = crate::common::binaries::script(site.dir.path(), "yt-dlp", &answer);
    site.downloader = Downloader::builder(Libraries::new(ytdlp, "ffmpeg".into()), site.dir.path().join("output"))
        .build()
        .await
        .unwrap();
    Mock::given(path("/refused"))
        .respond_with(wiremock::ResponseTemplate::new(403))
        .mount(&site.server)
        .await;
    let mut refused = site.video();
    for format in &mut refused.formats {
        format.download_info.url = Some(format!("{}/refused", site.server.uri()));
    }

    let file = site.downloader.download_video(&refused, "x.mp4").await.unwrap();
    decode(&file);
    let range = PartialRange::time_range(17.0, 24.0).unwrap();
    let downloader = &site.downloader;
    let clip = downloader.download_video_partial(&refused, &range, "clip.mp4").await;
    assert_clip(&clip.unwrap(), 7.0);

    // Still refused with new URLs: one more try, not an endless loop
    std::fs::remove_file(site.dir.path().join("calls")).unwrap();
    std::fs::write(
        site.dir.path().join("fresh.json"),
        serde_json::to_string(&refused).unwrap(),
    )
    .unwrap();
    let error = downloader
        .download(&refused, "y.m4a")
        .execute_audio_stream()
        .await
        .unwrap_err();
    assert_eq!(error.http_status(), Some(403));
    let calls = std::fs::read_to_string(site.dir.path().join("calls")).unwrap();
    assert_eq!(calls.lines().count(), 1);
}
