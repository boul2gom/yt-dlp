//! Download builder for fluent download API.
//!
//! This module provides a builder pattern for configuring and executing downloads.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::client::Downloader;
#[doc(hidden)]
pub use crate::client::streams::pipeline::mux::DualProgressTracker;
use crate::client::streams::pipeline::mux::{MuxRequest, clip_input, select_streams, temp_stream};
use crate::client::streams::pipeline::partial::resolve_clip;
use crate::client::streams::pipeline::transfer::TransferOptions;
use crate::client::streams::selection::VideoSelection;
use crate::download::DownloadPriority;
use crate::download::engine::partial::PartialRange;
use crate::download::types::ProgressCallback;
use crate::error::Result;
use crate::executor::{FfmpegArgs, run_ffmpeg_with_tempfile};
use crate::metadata::MetadataManager;
use crate::model::Video;
use crate::model::format::{Format, FormatType};
use crate::model::selector::{
    AudioCodecPreference, AudioQuality, StoryboardQuality, ThumbnailQuality, VideoCodecPreference, VideoQuality,
};
use crate::utils::{create_parent_dir, try_extension};

/// Mode for video or audio download.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum DownloadMode {
    /// Automatically determine mode based on output file extension.
    /// Recognized audio extensions (.mp3, .m4a, .aac, .opus, .ogg, .flac, .wav, .alac, .wma)
    /// activate audio-only download; all other extensions use video+audio download.
    #[default]
    Auto,
    /// Download both video and audio streams and combine them.
    VideoAudio,
    /// Download only the audio stream (and transcode if the target format requires it).
    AudioOnly,
}

/// Tests whether a file extension corresponds to an audio-only format.
pub fn is_audio_extension(ext: &str) -> bool {
    matches!(
        ext.trim_start_matches('.').to_ascii_lowercase().as_str(),
        "mp3" | "m4a" | "aac" | "opus" | "ogg" | "flac" | "wav" | "alac" | "wma"
    )
}

/// Tests whether `output` is an audio file of another type than `format`.
pub(crate) fn needs_conversion(output: &Path, format: &Format) -> bool {
    output
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|ext| is_audio_extension(ext) && !ext.eq_ignore_ascii_case(format.download_info.ext.as_str()))
}

/// Builder for configuring and executing video downloads.
///
/// Provides a fluent API for downloading videos with custom quality,
/// codec preferences, and progress tracking.
pub struct DownloadBuilder<'a> {
    pub(super) downloader: &'a Downloader,
    pub(super) video: &'a Video,
    pub(super) output: PathBuf,
    pub(super) video_quality: Option<VideoQuality>,
    pub(super) audio_quality: Option<AudioQuality>,
    pub(super) video_codec: Option<VideoCodecPreference>,
    pub(super) audio_codec: Option<AudioCodecPreference>,
    pub(super) storyboard_quality: Option<StoryboardQuality>,
    pub(super) thumbnail_quality: Option<ThumbnailQuality>,
    pub(super) priority: DownloadPriority,
    pub(super) progress_callback: Option<Box<dyn Fn(f64) + Send + Sync>>,
    pub(super) partial_range: Option<PartialRange>,
    pub(super) mode: DownloadMode,
    pub(super) embed_thumbnail: bool,
}

impl<'a> DownloadBuilder<'a> {
    /// Creates a new download builder.
    ///
    /// # Arguments
    ///
    /// * `downloader` - Reference to the Downloader client
    /// * `video` - The video to download
    /// * `output` - Output path for the downloaded file
    pub fn new(downloader: &'a Downloader, video: &'a Video, output: impl Into<PathBuf>) -> Self {
        let output = output.into();

        tracing::debug!(
            video_id = %video.id,
            output = ?output,
            "📥 Creating new DownloadBuilder"
        );

        Self {
            downloader,
            video,
            output,
            video_quality: None,
            audio_quality: None,
            video_codec: None,
            audio_codec: None,
            storyboard_quality: None,
            thumbnail_quality: None,
            priority: DownloadPriority::Normal,
            progress_callback: None,
            partial_range: None,
            mode: DownloadMode::Auto,
            embed_thumbnail: false,
        }
    }

    /// Sets the desired video quality.
    ///
    /// # Arguments
    ///
    /// * `quality` - The desired video quality level
    ///
    /// # Returns
    ///
    /// The modified `DownloadBuilder` instance.
    pub fn video_quality(mut self, quality: VideoQuality) -> Self {
        self.video_quality = Some(quality);
        self
    }

    /// Sets the desired audio quality.
    ///
    /// # Arguments
    ///
    /// * `quality` - The desired audio quality level
    ///
    /// # Returns
    ///
    /// The modified `DownloadBuilder` instance.
    pub fn audio_quality(mut self, quality: AudioQuality) -> Self {
        self.audio_quality = Some(quality);
        self
    }

    /// Sets the preferred video codec.
    ///
    /// # Arguments
    ///
    /// * `codec` - The preferred video codec
    ///
    /// # Returns
    ///
    /// The modified `DownloadBuilder` instance.
    pub fn video_codec(mut self, codec: VideoCodecPreference) -> Self {
        self.video_codec = Some(codec);
        self
    }

    /// Sets the preferred audio codec.
    ///
    /// # Arguments
    ///
    /// * `codec` - The preferred audio codec
    ///
    /// # Returns
    ///
    /// The modified `DownloadBuilder` instance.
    pub fn audio_codec(mut self, codec: AudioCodecPreference) -> Self {
        self.audio_codec = Some(codec);
        self
    }

    /// Sets the desired storyboard quality.
    ///
    /// # Arguments
    ///
    /// * `quality` - The desired storyboard quality level
    ///
    /// # Returns
    ///
    /// The modified `DownloadBuilder` instance.
    pub fn storyboard_quality(mut self, quality: StoryboardQuality) -> Self {
        self.storyboard_quality = Some(quality);
        self
    }

    /// Sets the desired thumbnail quality.
    ///
    /// # Arguments
    ///
    /// * `quality` - The desired thumbnail quality level
    ///
    /// # Returns
    ///
    /// The modified `DownloadBuilder` instance.
    pub fn thumbnail_quality(mut self, quality: ThumbnailQuality) -> Self {
        self.thumbnail_quality = Some(quality);
        self
    }

    /// Enables or disables embedding the video thumbnail into the downloaded file.
    ///
    /// If enabled, the thumbnail is downloaded into a temporary file and embedded into
    /// the output file's metadata (e.g. ID3 APIC for MP3, cover art for M4A/MP4,
    /// Vorbis comment for FLAC/OGG, or attachment for WebM/MKV).
    ///
    /// # Arguments
    ///
    /// * `embed` - Whether to embed the thumbnail
    ///
    /// # Returns
    ///
    /// The modified `DownloadBuilder` instance.
    pub fn embed_thumbnail(mut self, embed: bool) -> Self {
        self.embed_thumbnail = embed;
        self
    }

    /// Sets the desired thumbnail quality and enables embedding it into the downloaded file.
    ///
    /// # Arguments
    ///
    /// * `quality` - The desired thumbnail quality level
    ///
    /// # Returns
    ///
    /// The modified `DownloadBuilder` instance.
    pub fn embed_thumbnail_quality(mut self, quality: ThumbnailQuality) -> Self {
        self.embed_thumbnail = true;
        self.thumbnail_quality = Some(quality);
        self
    }

    /// Returns whether thumbnail embedding is enabled.
    pub fn is_embed_thumbnail_enabled(&self) -> bool {
        self.embed_thumbnail
    }

    /// Returns the configured thumbnail quality preference, if any.
    pub fn resolved_thumbnail_quality(&self) -> Option<ThumbnailQuality> {
        self.thumbnail_quality
    }

    /// Sets the download priority.
    ///
    /// # Arguments
    ///
    /// * `priority` - The download priority level
    ///
    /// # Returns
    ///
    /// The modified `DownloadBuilder` instance.
    pub fn priority(mut self, priority: DownloadPriority) -> Self {
        self.priority = priority;
        self
    }

    /// Sets a progress callback function.
    ///
    /// The callback receives a value between 0.0 and 1.0 representing download progress.
    pub fn with_progress<F>(mut self, callback: F) -> Self
    where
        F: Fn(f64) + Send + Sync + 'static,
    {
        self.progress_callback = Some(Box::new(callback));
        self
    }

    /// Forces audio-only download mode.
    ///
    /// In audio-only mode, only the audio stream is downloaded (no video stream will be fetched).
    /// If the target file format requires transcoding (e.g. `.mp3`), FFmpeg is automatically
    /// invoked to encode into the target container.
    pub fn audio_only(mut self) -> Self {
        self.mode = DownloadMode::AudioOnly;
        self
    }

    /// Sets the download mode explicitly.
    pub fn mode(mut self, mode: DownloadMode) -> Self {
        self.mode = mode;
        self
    }

    /// Resolves the effective download mode.
    ///
    /// If set to [`DownloadMode::Auto`], checks the file extension of the output path:
    /// recognized audio extensions (.mp3, .m4a, .aac, .opus, .ogg, .flac, .wav, .alac, .wma)
    /// resolve to [`DownloadMode::AudioOnly`], while all other extensions resolve to
    /// [`DownloadMode::VideoAudio`].
    pub fn resolved_mode(&self) -> DownloadMode {
        match self.mode {
            DownloadMode::Auto => {
                let ext = self.output.extension().and_then(|e| e.to_str()).unwrap_or("");
                if is_audio_extension(ext) {
                    DownloadMode::AudioOnly
                } else {
                    DownloadMode::VideoAudio
                }
            }
            mode => mode,
        }
    }

    /// Sets a partial range for downloading only a portion of the video.
    ///
    /// # Arguments
    ///
    /// * `range` - The partial range to download (time range or chapter range)
    ///
    /// # Returns
    ///
    /// The modified `DownloadBuilder` instance.
    pub fn partial(mut self, range: PartialRange) -> Self {
        self.partial_range = Some(range);
        self
    }

    /// Helper method to set a time range for partial download.
    ///
    /// # Arguments
    ///
    /// * `start` - Start time in seconds (must be non-negative)
    /// * `end` - End time in seconds (must be greater than `start`)
    ///
    /// # Errors
    ///
    /// Returns an error if the time range is invalid.
    ///
    /// # Returns
    ///
    /// The modified `DownloadBuilder` instance.
    pub fn time_range(self, start: f64, end: f64) -> Result<Self> {
        Ok(self.partial(PartialRange::time_range(start, end)?))
    }

    /// Helper method to download a single chapter.
    ///
    /// # Arguments
    ///
    /// * `index` - Chapter index (0-based)
    ///
    /// # Returns
    ///
    /// The modified `DownloadBuilder` instance.
    pub fn chapter(self, index: usize) -> Self {
        self.partial(PartialRange::single_chapter(index))
    }

    /// Helper method to download a range of chapters.
    ///
    /// # Arguments
    ///
    /// * `start` - First chapter index (0-based)
    /// * `end` - Last chapter index (0-based, inclusive, must be >= `start`)
    ///
    /// # Errors
    ///
    /// Returns an error if `start > end`.
    ///
    /// # Returns
    ///
    /// The modified `DownloadBuilder` instance.
    pub fn chapters(self, start: usize, end: usize) -> Result<Self> {
        Ok(self.partial(PartialRange::chapter_range(start, end)?))
    }

    /// Executes the download with the configured options.
    ///
    /// Depending on [`DownloadBuilder::resolved_mode`], this either downloads both video and
    /// audio streams and combines them, or downloads only the audio stream (with automatic
    /// transcoding if required, such as to MP3).
    ///
    /// # Errors
    ///
    /// Returns an error if the download fails, format is unavailable, or FFmpeg fails.
    ///
    /// # Returns
    ///
    /// Returns the path to the downloaded file.
    pub async fn execute(self) -> Result<PathBuf> {
        match self.resolved_mode() {
            DownloadMode::AudioOnly => self.execute_audio_only().await,
            DownloadMode::VideoAudio | DownloadMode::Auto => self.execute_video_and_audio().await,
        }
    }

    /// Downloads the sound, then copies or transcodes it into the requested file type.
    pub(super) async fn execute_audio_only(mut self) -> Result<PathBuf> {
        let output = self.output_path();
        let clip = self.clip()?;
        let quality = self.audio_quality.unwrap_or(AudioQuality::Best);
        let codec = self.audio_codec.clone().unwrap_or(AudioCodecPreference::Any);
        // Some sites only offer the sound along with the image
        let format = self
            .video
            .select_audio_format(quality, codec)
            .or_else(|| {
                self.video
                    .select_combined_format(VideoQuality::Best, VideoCodecPreference::Any)
            })
            .ok_or_else(|| Self::format_not_available(self.video, FormatType::Audio))?;
        tracing::debug!(video_id = %self.video.id, format_id = format.format_id, output = ?output, "📥 Downloading audio");

        create_parent_dir(&output).await?;
        let callback: Option<Arc<dyn Fn(f64) + Send + Sync>> = self.progress_callback.take().map(Arc::from);
        let source = temp_stream(&output, format);
        self.downloader
            .fetch_stream(format, source.path(), clip, self.transfer_options(callback.clone()))
            .await?;

        let extension = try_extension(&output)?.to_lowercase();
        let mut args = clip_input(FfmpegArgs::new(), source.path(), clip)?.args(["-map", "0:a:0"]);
        if let Some((start, end)) = clip {
            args = args.args(["-t", &format!("{:.3}", end - start), "-map_chapters", "-1"]);
        }
        args = args.args(audio_output_args(&extension, format).iter().copied());
        let ffmpeg = &self.downloader.libraries.ffmpeg;
        run_ffmpeg_with_tempfile(ffmpeg, &output, &extension, args, self.downloader.timeout).await?;

        let metadata = MetadataManager::with_ffmpeg_path(ffmpeg);
        if let Err(e) = metadata.add_metadata(&output, self.video).await {
            tracing::warn!(output = ?output, error = %e, "Failed to add metadata to audio file");
        }
        self.maybe_embed_thumbnail(&output).await;

        if let Some(callback) = callback {
            callback(1.0);
        }
        Ok(output)
    }

    /// Downloads image and sound, and combines them.
    async fn execute_video_and_audio(mut self) -> Result<PathBuf> {
        let output = self.output_path();
        let (video_format, audio_format) = select_streams(
            self.video,
            &output,
            (
                self.video_quality.unwrap_or(VideoQuality::Best),
                self.video_codec.clone().unwrap_or(VideoCodecPreference::Any),
            ),
            (
                self.audio_quality.unwrap_or(AudioQuality::Best),
                self.audio_codec.clone().unwrap_or(AudioCodecPreference::Any),
            ),
        )?;

        let request = MuxRequest {
            video: Some(self.video),
            video_format,
            audio_format,
            clip: self.clip()?,
            priority: self.priority,
            on_progress: self.progress_callback.take(),
        };
        self.downloader.download_and_mux(request, &output).await?;
        self.maybe_embed_thumbnail(&output).await;
        Ok(output)
    }

    /// Returns the output path, relative to the output directory of the downloader if not absolute.
    pub(super) fn output_path(&self) -> PathBuf {
        self.downloader.output_dir.join(&self.output)
    }

    /// Returns the requested part of the video in seconds, if any.
    pub(super) fn clip(&self) -> Result<Option<(f64, f64)>> {
        self.partial_range
            .as_ref()
            .map(|range| resolve_clip(self.video, range))
            .transpose()
    }

    /// Builds the options of a single transfer that reports its progress from 0.0 to 1.0.
    pub(super) fn transfer_options(&self, callback: Option<Arc<dyn Fn(f64) + Send + Sync>>) -> TransferOptions {
        TransferOptions {
            priority: self.priority,
            on_progress: callback.map(ratio_callback),
            available_at: self.video.available_at,
            page_url: self.video.webpage_url.clone(),
            #[cfg(cache)]
            is_temporary: false,
        }
    }

    /// Embeds the thumbnail into the output file if `embed_thumbnail` is enabled.
    ///
    /// Uses best effort: if thumbnail downloading or embedding fails, emits a warning
    /// log without failing the main download.
    async fn maybe_embed_thumbnail(&self, output_path: &Path) {
        if !self.embed_thumbnail {
            return;
        }

        let quality = self.thumbnail_quality.unwrap_or(ThumbnailQuality::Best);
        let Some(thumbnail) = self.video.select_thumbnail(quality) else {
            tracing::warn!(
                video_id = %self.video.id,
                "No thumbnail found to embed into output file"
            );
            return;
        };

        let thumb_ext = thumbnail
            .url
            .split('?')
            .next()
            .and_then(|u| u.rsplit('.').next())
            .unwrap_or("jpg");

        let thumb_guard = crate::utils::fs::create_temp_file("thumb_embed", thumb_ext);
        let thumb_path = thumb_guard.path().to_path_buf();

        match self
            .downloader
            .download_thumbnail(self.video, quality, &thumb_path)
            .await
        {
            Ok(_) => {
                let metadata_manager =
                    crate::metadata::MetadataManager::with_ffmpeg_path(&self.downloader.libraries.ffmpeg);
                if let Err(e) = metadata_manager.add_thumbnail_to_file(output_path, &thumb_path).await {
                    tracing::warn!(
                        output = ?output_path,
                        error = %e,
                        "Failed to embed thumbnail into output file"
                    );
                } else {
                    tracing::debug!(
                        output = ?output_path,
                        "✅ Successfully embedded thumbnail into output file"
                    );
                }
            }
            Err(e) => {
                tracing::warn!(
                    output = ?output_path,
                    error = %e,
                    "Failed to download thumbnail for embedding"
                );
            }
        }
    }
}

/// Adapts a callback expecting a ratio to one receiving byte counts.
pub(super) fn ratio_callback(callback: Arc<dyn Fn(f64) + Send + Sync>) -> ProgressCallback {
    Arc::new(move |downloaded, total| {
        if total > 0 {
            callback((downloaded as f64 / total as f64).clamp(0.0, 1.0));
        }
    })
}

/// Returns the FFmpeg arguments that write the sound of `format` to a file of the given extension,
/// without re-encoding when the file type accepts its codec.
fn audio_output_args(extension: &str, format: &Format) -> &'static [&'static str] {
    let codec = format.codec_info.audio_codec.as_deref().unwrap_or("");
    let is_aac = codec.contains("aac") || codec.contains("mp4a");
    let is_opus = codec.contains("opus");
    let is_vorbis = codec.contains("vorbis");

    match extension {
        "mp3" if codec == "mp3" => &["-c:a", "copy"],
        "mp3" => &["-c:a", "libmp3lame", "-b:a", "192k"],
        "m4a" | "aac" if is_aac => &["-c:a", "copy"],
        "m4a" | "aac" => &["-c:a", "aac", "-b:a", "192k"],
        "opus" if is_opus => &["-c:a", "copy"],
        "ogg" | "webm" if is_opus || is_vorbis => &["-c:a", "copy"],
        "opus" | "ogg" | "webm" => &["-c:a", "libopus", "-b:a", "160k"],
        "flac" => &["-c:a", "flac"],
        "wav" => &["-c:a", "pcm_s16le"],
        // FFmpeg does not know this extension: Apple Lossless is stored in an M4A file
        "alac" => &["-c:a", "alac", "-f", "ipod"],
        "mka" | "mkv" => &["-c:a", "copy"],
        _ => &[],
    }
}
