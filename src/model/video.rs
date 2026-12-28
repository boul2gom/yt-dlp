//! Video model and related operations.
//!
//! This module contains the Video struct and all its implementations,
//! including format selection and comparison logic.

use std::collections::HashMap;
use std::fmt;

use serde::{Deserialize, Serialize};
use serde_with::{DefaultOnNull, VecSkipError, serde_as};

use crate::model::caption::{AutomaticCaption, Subtitle};
use crate::model::chapter::Chapter;
use crate::model::comment::Comment;
use crate::model::format::{Format, FormatType};
use crate::model::heatmap::Heatmap;
use crate::model::thumbnail::Thumbnail;
use crate::model::utils::serde::{LogSkipped, json_lenient};

/// CDN lifetime for YouTube format stream URLs after their `available_at` timestamp.
/// YouTube URLs typically expire approximately 6 hours after being fetched.
pub const FORMAT_URL_LIFETIME: i64 = 6 * 3600;

// Import DrmStatus from parent module
use super::DrmStatus;

/// Represents a YouTube video, the output of 'yt-dlp'.
#[serde_as]
#[serde_with::apply(Option => #[serde(default, deserialize_with = "json_lenient")])]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Video {
    /// The ID of the video.
    pub id: String,
    /// The title of the video.
    pub title: String,
    /// The title before yt-dlp replaces an empty one.
    pub fulltitle: Option<String>,
    /// A secondary title of the video.
    pub alt_title: Option<String>,
    /// An alternative identifier of the video, not necessarily unique.
    pub display_id: Option<String>,
    /// The thumbnail URL of the video, usually the highest quality.
    pub thumbnail: Option<String>,
    /// The description of the video.
    pub description: Option<String>,
    /// If the video is public, unlisted, or private.
    pub availability: Option<String>,
    /// The upload date of the video.
    #[serde(rename = "timestamp")]
    pub upload_date: Option<i64>,
    /// The upload day in UTC (YYYYMMDD). Some sites give it without the exact time of `upload_date`.
    #[serde(rename = "upload_date")]
    pub upload_day: Option<String>,
    /// Unix timestamp of the last modification of the video.
    pub modified_timestamp: Option<i64>,
    /// The day of the last modification in UTC (YYYYMMDD).
    pub modified_date: Option<String>,
    /// The duration of the video in seconds.
    pub duration: Option<f64>,
    /// The duration of the video as a human-readable string, e.g. '41:21'.
    pub duration_string: Option<String>,
    /// The canonical webpage URL of the video.
    pub webpage_url: Option<String>,
    /// The last part of the path of `webpage_url`, e.g. 'watch'.
    pub webpage_url_basename: Option<String>,
    /// The domain of `webpage_url`, e.g. 'youtube.com'.
    pub webpage_url_domain: Option<String>,
    /// The URL given to yt-dlp.
    pub original_url: Option<String>,
    /// Whether the URL is the one of a media file (generic extractor only).
    pub direct: Option<bool>,
    /// Unix timestamp of when yt-dlp fetched the video.
    pub epoch: Option<i64>,
    /// Timestamp (Unix seconds) when the video media streams become available for download.
    /// YouTube pre-roll ad restrictions delay stream availability until this time.
    pub available_at: Option<i64>,
    /// The primary language of the video, e.g. 'fr' or 'en'.
    pub language: Option<String>,
    /// The type of media: 'video', 'short', 'podcast', etc.
    pub media_type: Option<String>,
    /// Whether the video is currently a live stream.
    pub is_live: Option<bool>,
    /// Whether the video was originally a live stream.
    pub was_live: Option<bool>,
    /// Unix timestamp of a scheduled premiere or live start time.
    pub release_timestamp: Option<i64>,
    /// The release day in UTC (YYYYMMDD).
    pub release_date: Option<String>,
    /// Release year, if different from the upload year.
    pub release_year: Option<i64>,
    /// The number of concurrent viewers (live streams only).
    pub concurrent_view_count: Option<i64>,

    /// The number of views the video has.
    pub view_count: Option<i64>,
    /// The number of likes the video has. None, when the author has hidden it.
    pub like_count: Option<i64>,
    /// The number of dislikes the video has.
    pub dislike_count: Option<i64>,
    /// The number of reposts of the video.
    pub repost_count: Option<i64>,
    /// The number of times the video was saved or bookmarked.
    pub save_count: Option<i64>,
    /// The average rating given by users. The scale depends on the site.
    pub average_rating: Option<f64>,
    /// The number of comments the video has. None, when the author has disabled comments.
    pub comment_count: Option<i64>,
    /// The comments of the video. Empty unless yt-dlp runs with `--write-comments`.
    #[serde(default, deserialize_with = "json_lenient")]
    pub comments: Vec<Comment>,

    /// The channel display name.
    pub channel: Option<String>,
    /// The channel ID, not the @username.
    pub channel_id: Option<String>,
    /// The URL of the channel.
    pub channel_url: Option<String>,
    /// The number of subscribers the channel has.
    pub channel_follower_count: Option<i64>,

    /// The uploader name (often legacy or same as channel).
    pub uploader: Option<String>,
    /// The uploader ID.
    pub uploader_id: Option<String>,
    /// The URL of the uploader's profile page.
    pub uploader_url: Option<String>,
    /// Whether the channel has a verified badge.
    pub channel_is_verified: Option<bool>,
    /// The creators of the video.
    #[serde(default, deserialize_with = "json_lenient")]
    pub creators: Vec<String>,
    /// The cast of the video.
    #[serde(default, deserialize_with = "json_lenient")]
    pub cast: Vec<String>,
    /// The license of the video.
    pub license: Option<String>,
    /// Where the video was filmed.
    pub location: Option<String>,

    /// The start time asked for in the URL, in seconds.
    pub start_time: Option<f64>,
    /// The end time asked for in the URL, in seconds.
    pub end_time: Option<f64>,
    /// The start time of the part to cut from the original video, in seconds.
    pub section_start: Option<f64>,
    /// The end time of the part to cut from the original video, in seconds.
    pub section_end: Option<f64>,

    /// The available formats of the video.
    #[serde(default)]
    #[serde_as(deserialize_as = "DefaultOnNull<VecSkipError<_, LogSkipped>>")]
    pub formats: Vec<Format>,
    /// The thumbnails of the video.
    #[serde(default)]
    #[serde_as(deserialize_as = "DefaultOnNull<VecSkipError<_, LogSkipped>>")]
    pub thumbnails: Vec<Thumbnail>,
    /// The automatic captions of the video.
    #[serde(default)]
    #[serde_as(deserialize_as = "DefaultOnNull<HashMap<_, VecSkipError<_, LogSkipped>>>")]
    pub automatic_captions: HashMap<String, Vec<AutomaticCaption>>,
    /// The subtitles of the video (user-uploaded and automatic).
    #[serde(default)]
    #[serde_as(deserialize_as = "DefaultOnNull<HashMap<_, VecSkipError<_, LogSkipped>>>")]
    pub subtitles: HashMap<String, Vec<Subtitle>>,
    /// The chapters of the video.
    #[serde(default)]
    #[serde_as(deserialize_as = "DefaultOnNull")]
    pub chapters: Vec<Chapter>,
    /// The heatmap data for the video (most replayed segments).
    pub heatmap: Option<Heatmap>,

    /// The tags of the video.
    #[serde(default)]
    #[serde_as(deserialize_as = "DefaultOnNull")]
    pub tags: Vec<String>,
    /// The categories of the video.
    #[serde(default)]
    #[serde_as(deserialize_as = "DefaultOnNull")]
    pub categories: Vec<String>,

    /// If the video is age restricted, the age limit is different from 0.
    ///
    /// Missing from generic extractor output, where it defaults to 0 (no restriction).
    #[serde(default)]
    #[serde_as(deserialize_as = "DefaultOnNull")]
    pub age_limit: i64,
    /// If the video is available in the country.
    #[serde(rename = "_has_drm")]
    pub has_drm: Option<DrmStatus>,
    /// If the video was a live stream.
    ///
    /// Missing from generic extractor output.
    pub live_status: Option<String>,
    /// If the video is playable in an embed.
    ///
    /// Missing from generic extractor output.
    pub playable_in_embed: Option<bool>,

    /// The extractor information.
    #[serde(flatten)]
    pub extractor_info: ExtractorInfo,
    /// The details of the track, when the video is music.
    #[serde(flatten)]
    pub music_info: MusicInfo,
    /// The details of the episode, when the video is part of a series, a podcast or a course.
    #[serde(flatten)]
    pub series_info: SeriesInfo,
    /// The version of 'yt-dlp' used to fetch the video.
    #[serde(rename = "_version")]
    pub version: Version,
}

/// Represents the music information of a video.
#[serde_with::apply(Option => #[serde(default, deserialize_with = "json_lenient")])]
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct MusicInfo {
    /// The title of the track.
    pub track: Option<String>,
    /// The number of the track within its album or disc.
    pub track_number: Option<i64>,
    /// The ID of the track.
    pub track_id: Option<String>,
    /// The artists of the track.
    #[serde(default, deserialize_with = "json_lenient")]
    pub artists: Vec<String>,
    /// The composers of the piece.
    #[serde(default, deserialize_with = "json_lenient")]
    pub composers: Vec<String>,
    /// The genres of the track.
    #[serde(default, deserialize_with = "json_lenient")]
    pub genres: Vec<String>,
    /// The title of the album.
    pub album: Option<String>,
    /// The type of the album, e.g. 'Demo' or 'Compilation'.
    pub album_type: Option<String>,
    /// The artists of the album.
    #[serde(default, deserialize_with = "json_lenient")]
    pub album_artists: Vec<String>,
    /// The number of the disc the track belongs to.
    pub disc_number: Option<i64>,
}

/// Represents the place of a video in a series, a podcast or a course.
#[serde_with::apply(Option => #[serde(default, deserialize_with = "json_lenient")])]
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SeriesInfo {
    /// The title of the series or programme.
    pub series: Option<String>,
    /// The ID of the series or programme.
    pub series_id: Option<String>,
    /// The title of the season.
    pub season: Option<String>,
    /// The number of the season.
    pub season_number: Option<i64>,
    /// The ID of the season.
    pub season_id: Option<String>,
    /// The title of the episode.
    pub episode: Option<String>,
    /// The number of the episode within its season.
    pub episode_number: Option<i64>,
    /// The ID of the episode.
    pub episode_id: Option<String>,
    /// The title of the chapter the video belongs to.
    pub chapter: Option<String>,
    /// The number of the chapter the video belongs to.
    pub chapter_number: Option<i64>,
    /// The ID of the chapter the video belongs to.
    pub chapter_id: Option<String>,
}

/// Represents the extractor information.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExtractorInfo {
    /// The id of the extractor.
    pub extractor: String,
    /// The name of the extractor.
    pub extractor_key: String,
}

/// Represents the version of 'yt-dlp' used to fetch the video.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Version {
    /// The version of 'yt-dlp', e.g. '2024.10.22'.
    pub version: String,
    /// The commit hash of the current 'yt-dlp' version, if not a release.
    pub current_git_head: Option<String>,
    /// The commit hash of the release 'yt-dlp' version.
    pub release_git_head: Option<String>,
    /// The repository of the 'yt-dlp' version used, e.g. 'yt-dlp/yt-dlp'.
    pub repository: String,
}

impl Video {
    /// Returns the chapters of the video.
    ///
    /// # Returns
    ///
    /// A slice containing all chapters in the video
    pub fn get_chapters(&self) -> &[Chapter] {
        &self.chapters
    }

    /// Finds the chapter at a specific timestamp.
    ///
    /// # Arguments
    ///
    /// * `timestamp` - The timestamp in seconds
    ///
    /// # Returns
    ///
    /// The chapter containing the timestamp, or None if no chapter matches
    pub fn get_chapter_at_time(&self, timestamp: f64) -> Option<&Chapter> {
        self.get_chapters()
            .iter()
            .find(|chapter| chapter.contains_timestamp(timestamp))
    }

    /// Checks if the video has chapters.
    ///
    /// # Returns
    ///
    /// true if the video has at least one chapter, false otherwise
    pub fn has_chapters(&self) -> bool {
        !self.get_chapters().is_empty()
    }

    /// Returns the heatmap data for the video if available.
    ///
    /// # Returns
    ///
    /// A reference to the heatmap, or None if no heatmap data is available
    pub fn get_heatmap(&self) -> Option<&Heatmap> {
        self.heatmap.as_ref()
    }

    /// Checks if the video has heatmap data.
    ///
    /// # Returns
    ///
    /// true if the video has heatmap data, false otherwise
    pub fn has_heatmap(&self) -> bool {
        self.heatmap.is_some()
    }

    /// Returns the earliest `available_at` timestamp across all downloadable formats.
    ///
    /// Excludes storyboard and manifest formats since their URLs do not have CDN expiry.
    ///
    /// # Returns
    ///
    /// The minimum `available_at` Unix timestamp, or `None` if no format carries this field.
    pub fn formats_available_at(&self) -> Option<i64> {
        self.formats
            .iter()
            .filter(|f| !matches!(f.format_type(), FormatType::Storyboard | FormatType::Manifest))
            .filter_map(|f| f.available_at)
            .min()
    }

    /// Returns the required `available_at` timestamp across the video and all downloadable formats.
    ///
    /// Following yt-dlp's extractor/downloader behavior, streams cannot be downloaded
    /// until this timestamp (due to YouTube pre-roll ad restrictions). The maximum is
    /// taken across all formats to ensure both audio and video streams are unlocked.
    ///
    /// # Returns
    ///
    /// The maximum `available_at` Unix timestamp, or `None` if no format carries this field.
    pub fn required_available_at(&self) -> Option<i64> {
        self.available_at
            .into_iter()
            .chain(
                self.formats
                    .iter()
                    .filter(|f| !matches!(f.format_type(), FormatType::Storyboard | FormatType::Manifest))
                    .filter_map(|f| f.available_at),
            )
            .max()
    }

    /// Returns true if the format stream URLs are still within their CDN lifetime.
    ///
    /// YouTube CDN URLs expire approximately [`FORMAT_URL_LIFETIME`] seconds after the
    /// `available_at` timestamp. If `available_at` is in the future, the URLs are newly
    /// issued and pending availability. Returns `true` when no `available_at` data is present
    /// (falls back to the fixed TTL configured on the cache).
    ///
    /// # Returns
    ///
    /// `true` if format URLs are fresh or if expiry data is unavailable.
    pub fn are_format_urls_fresh(&self) -> bool {
        let Some(available_at) = self.required_available_at() else {
            return true;
        };
        let now = crate::utils::current_timestamp();
        if now <= available_at {
            return true;
        }
        now < available_at + FORMAT_URL_LIFETIME
    }

    /// Returns the best thumbnail by resolution (width × height), breaking ties by preference.
    ///
    /// Falls back to the highest-preference thumbnail if none have resolution metadata.
    ///
    /// # Returns
    ///
    /// A reference to the best `Thumbnail`, or `None` if the list is empty.
    pub fn best_thumbnail(&self) -> Option<&Thumbnail> {
        self.thumbnails
            .iter()
            .filter(|t| t.width.is_some() && t.height.is_some())
            .max_by_key(|t| (t.width.unwrap_or(0) * t.height.unwrap_or(0), t.preference))
            .or_else(|| self.thumbnails.iter().max_by_key(|t| t.preference))
    }

    /// Returns the worst thumbnail by resolution (width × height), breaking ties by preference.
    ///
    /// Falls back to the lowest-preference thumbnail if none have resolution metadata.
    ///
    /// # Returns
    ///
    /// A reference to the worst `Thumbnail`, or `None` if the list is empty.
    pub fn worst_thumbnail(&self) -> Option<&Thumbnail> {
        self.thumbnails
            .iter()
            .filter(|t| t.width.is_some() && t.height.is_some())
            .min_by_key(|t| (t.width.unwrap_or(0) * t.height.unwrap_or(0), t.preference))
            .or_else(|| self.thumbnails.iter().min_by_key(|t| t.preference))
    }

    /// Returns the smallest thumbnail that meets the given minimum dimensions.
    ///
    /// Useful when you need at least a certain resolution without over-fetching.
    ///
    /// # Arguments
    ///
    /// * `min_width` - Minimum width in pixels.
    /// * `min_height` - Minimum height in pixels.
    ///
    /// # Returns
    ///
    /// The smallest `Thumbnail` satisfying the constraints, or `None` if none qualify.
    pub fn thumbnail_for_size(&self, min_width: u32, min_height: u32) -> Option<&Thumbnail> {
        self.thumbnails
            .iter()
            .filter(|t| {
                t.width.is_some_and(|w| w >= min_width as i64) && t.height.is_some_and(|h| h >= min_height as i64)
            })
            .min_by_key(|t| t.width.unwrap_or(0) * t.height.unwrap_or(0))
    }

    /// Returns the best storyboard format (most fragments, then highest resolution).
    ///
    /// Storyboard formats are grids of video preview images embedded in MHTML fragments.
    /// The best storyboard has the most fragments (temporal coverage) and the largest
    /// per-frame resolution as a tiebreaker.
    ///
    /// # Returns
    ///
    /// A reference to the best storyboard `Format`, or `None` if no storyboard is available.
    pub fn best_storyboard_format(&self) -> Option<&Format> {
        self.formats
            .iter()
            .filter(|f| f.format_type() == FormatType::Storyboard)
            .max_by(|a, b| {
                let a_frags = a.storyboard_info.fragments.as_ref().map_or(0, Vec::len);
                let b_frags = b.storyboard_info.fragments.as_ref().map_or(0, Vec::len);
                let a_area =
                    a.video_resolution.width.unwrap_or(0) as u64 * a.video_resolution.height.unwrap_or(0) as u64;
                let b_area =
                    b.video_resolution.width.unwrap_or(0) as u64 * b.video_resolution.height.unwrap_or(0) as u64;
                a_frags.cmp(&b_frags).then_with(|| a_area.cmp(&b_area))
            })
    }

    /// Returns the worst storyboard format (fewest fragments, then lowest resolution).
    ///
    /// # Returns
    ///
    /// A reference to the worst storyboard `Format`, or `None` if no storyboard is available.
    pub fn worst_storyboard_format(&self) -> Option<&Format> {
        self.formats
            .iter()
            .filter(|f| f.format_type() == FormatType::Storyboard)
            .min_by(|a, b| {
                let a_frags = a.storyboard_info.fragments.as_ref().map_or(0, Vec::len);
                let b_frags = b.storyboard_info.fragments.as_ref().map_or(0, Vec::len);
                let a_area =
                    a.video_resolution.width.unwrap_or(0) as u64 * a.video_resolution.height.unwrap_or(0) as u64;
                let b_area =
                    b.video_resolution.width.unwrap_or(0) as u64 * b.video_resolution.height.unwrap_or(0) as u64;
                a_frags.cmp(&b_frags).then_with(|| a_area.cmp(&b_area))
            })
    }

    /// Returns the best format that contains both audio and video.
    ///
    /// # Returns
    ///
    /// The best combined `Format`, or an error if none are available.
    pub fn best_audio_video_format(&self) -> Result<&Format, crate::error::Error> {
        self.formats
            .iter()
            // yt-dlp sorts the formats from worst to best
            .rfind(|f| f.format_type().is_audio_and_video())
            .ok_or_else(|| crate::error::Error::FormatNotAvailable {
                video_id: self.id.clone(),
                format_type: FormatType::AudioVideo,
                available_formats: self.formats.iter().map(|f| f.format_id.clone()).collect(),
            })
    }

    /// Returns whether the video is currently a live stream.
    ///
    /// # Returns
    ///
    /// `true` if the video is currently being broadcast live.
    #[cfg(any(feature = "live-recording", feature = "live-streaming"))]
    pub fn is_currently_live(&self) -> bool {
        const STATUS: &str = "is_live";

        self.is_live == Some(true) || self.live_status.as_deref() == Some(STATUS)
    }

    /// Returns whether the video is an upcoming/scheduled stream.
    ///
    /// # Returns
    ///
    /// `true` if the video is scheduled but has not started yet.
    #[cfg(any(feature = "live-recording", feature = "live-streaming"))]
    pub fn is_upcoming(&self) -> bool {
        const STATUS: &str = "is_upcoming";

        self.live_status.as_deref() == Some(STATUS)
    }

    /// Returns all formats using the HLS (m3u8) protocol.
    ///
    /// Live streams exclusively use HLS formats. Each format is a pre-muxed
    /// audio+video stream at a specific quality level.
    ///
    /// # Returns
    ///
    /// A vector of references to HLS formats, sorted by total bitrate (ascending).
    #[cfg(any(feature = "live-recording", feature = "live-streaming"))]
    pub fn live_formats(&self) -> Vec<&Format> {
        let mut formats: Vec<&Format> = self.formats.iter().filter(|f| f.protocol.is_hls()).collect();
        formats.sort_by(|a, b| {
            a.rates_info
                .total_rate
                .partial_cmp(&b.rates_info.total_rate)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        formats
    }
}

// Implementation of the Display trait for Video
impl fmt::Display for Video {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Video(id={}, title={:?}, channel={:?}, formats={})",
            self.id,
            self.title,
            self.channel.as_deref().unwrap_or("Unknown"),
            self.formats.len()
        )
    }
}

// Implementation of the Display trait for ExtractorInfo
impl fmt::Display for ExtractorInfo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "ExtractorInfo(extractor={}, key={})",
            self.extractor, self.extractor_key
        )
    }
}

// Implementation of the Display trait for Version
impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Version(version={}, repository={})", self.version, self.repository)
    }
}

// Implementation of Eq for structures that support it
impl Eq for Video {}
impl Eq for Version {}
impl Eq for ExtractorInfo {}

// Implementation of Hash for structures that support it
impl std::hash::Hash for Video {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.id.hash(state);
        self.title.hash(state);
        self.channel.hash(state);
        self.channel_id.hash(state);
    }
}

impl std::hash::Hash for Version {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.version.hash(state);
        self.repository.hash(state);
    }
}

impl std::hash::Hash for ExtractorInfo {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.extractor.hash(state);
        self.extractor_key.hash(state);
    }
}
