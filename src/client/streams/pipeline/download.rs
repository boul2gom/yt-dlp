use std::path::{Path, PathBuf};

use super::transfer::TransferOptions;
use crate::Downloader;
use crate::client::streams::selection::VideoSelection;
use crate::download::manager::EnqueueOptions;
use crate::error::Error;
use crate::model::Video;
use crate::model::format::{Format, FormatType};
use crate::model::selector::{
    AudioCodecPreference, AudioQuality, ThumbnailQuality, VideoCodecPreference, VideoQuality,
};

impl Downloader {
    /// Fetch the video, download it (video with audio) and returns its path.
    ///
    /// # Arguments
    ///
    /// * `video` - The `Video` metadata struct.
    /// * `output` - The output filename/path relative to the download directory.
    ///
    /// # Returns
    ///
    /// The path to the downloaded file.
    ///
    /// # Examples
    ///
    /// ```rust,no_run
    /// # use yt_dlp::Downloader;
    /// # use std::path::PathBuf;
    /// # use yt_dlp::client::deps::Libraries;
    /// # #[tokio::main]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let libraries = Libraries::new(PathBuf::from("libs/yt-dlp"), PathBuf::from("libs/ffmpeg"));
    /// # let downloader = Downloader::builder(libraries, "output").build().await?;
    /// let video = downloader.fetch_video_infos("https://www.youtube.com/watch?v=gXtp6C-3JKo").await?;
    /// let path = downloader.download_video(&video, "downloaded_video.mp4").await?;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn download_video(&self, video: &Video, output: impl AsRef<str>) -> crate::error::Result<PathBuf> {
        let output_path = self.output_dir.join(output.as_ref());
        self.download_video_to_path(video, &output_path).await
    }

    /// Fetch the video, download it (video with audio) to a specific path.
    ///
    /// # Arguments
    ///
    /// * `video` - The `Video` metadata struct.
    /// * `output` - The absolute or relative path to save the video to.
    ///
    /// # Returns
    ///
    /// The path to the downloaded file.
    pub async fn download_video_to_path(
        &self,
        video: &Video,
        output: impl Into<PathBuf>,
    ) -> crate::error::Result<PathBuf> {
        tracing::info!(title = video.title, "📥 Downloading video");

        self.download_video_with_quality_to_path(
            video,
            output,
            VideoQuality::Best,
            VideoCodecPreference::Any,
            AudioQuality::Best,
            AudioCodecPreference::Any,
        )
        .await
    }

    /// Download the video only, and returns its path.
    ///
    /// # Arguments
    ///
    /// * `video` - The `Video` metadata struct.
    /// * `output` - The output filename/path relative to the download directory.
    ///
    /// # Returns
    ///
    /// The path to the downloaded file.
    pub async fn download_video_stream(&self, video: &Video, output: impl AsRef<str>) -> crate::error::Result<PathBuf> {
        tracing::debug!(title = video.title, "📥 Downloading video stream");

        let best_video = video.best_video_format().ok_or_else(|| Error::FormatNotAvailable {
            video_id: video.id.clone(),
            format_type: FormatType::Video,
            available_formats: video.formats.iter().map(|f| f.format_id.clone()).collect(),
        })?;

        self.download_format(best_video, output).await
    }

    /// Download the video stream to a specific path.
    ///
    /// # Arguments
    ///
    /// * `video` - The `Video` metadata struct.
    /// * `output` - The absolute or relative path to save the video to.
    ///
    /// # Returns
    ///
    /// The path to the downloaded file.
    pub async fn download_video_stream_to_path(
        &self,
        video: &Video,
        output: impl Into<PathBuf>,
    ) -> crate::error::Result<PathBuf> {
        tracing::debug!(title = video.title, "📥 Downloading video stream to path");

        let best_video = video.best_video_format().ok_or_else(|| Error::FormatNotAvailable {
            video_id: video.id.clone(),
            format_type: FormatType::Video,
            available_formats: video.formats.iter().map(|f| f.format_id.clone()).collect(),
        })?;

        self.download_format_to_path(best_video, output).await
    }

    /// Downloads the thumbnail of a video.
    ///
    /// # Arguments
    ///
    /// * `video` - The `Video` metadata struct.
    /// * `quality` - The requested thumbnail quality.
    /// * `output` - The path to save the thumbnail to.
    ///
    /// # Returns
    ///
    /// The path to the downloaded thumbnail.
    pub async fn download_thumbnail(
        &self,
        video: &Video,
        quality: ThumbnailQuality,
        output: impl Into<PathBuf>,
    ) -> crate::error::Result<PathBuf> {
        let output: PathBuf = output.into();
        tracing::debug!(
            video_id = %video.id,
            quality = ?quality,
            "🖼️ Downloading thumbnail for {}", video.title
        );

        let thumbnail = video
            .select_thumbnail(quality)
            .ok_or_else(|| crate::error::Error::NoThumbnail {
                video_id: video.id.clone(),
            })?;

        let http_headers = self
            .user_agent
            .clone()
            .map(crate::model::format::HttpHeaders::browser_defaults);

        let request = EnqueueOptions {
            http_headers,
            ..EnqueueOptions::default()
        };
        self.transfer(&thumbnail.url, &output, request).await?;
        Ok(output)
    }

    /// Embeds a thumbnail image from a file into a media file's metadata.
    ///
    /// Supports MP3 (ID3 APIC), M4A/MP4 (cover art atom), FLAC/OGG/WAV (Vorbis comment / ID3 via lofty),
    /// and WebM/MKV (FFmpeg attachment).
    ///
    /// # Arguments
    ///
    /// * `media_path` - Path to the media file to embed the thumbnail into
    /// * `thumbnail_path` - Path to the image file to embed
    ///
    /// # Errors
    ///
    /// Returns an error if the media or thumbnail file cannot be read, or if writing tags fails.
    ///
    /// # Examples
    ///
    /// ```rust,no_run
    /// # use yt_dlp::Downloader;
    /// # use yt_dlp::client::deps::Libraries;
    /// # use std::path::PathBuf;
    /// # #[tokio::main]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let libraries = Libraries::new(PathBuf::from("libs/yt-dlp"), PathBuf::from("libs/ffmpeg"));
    /// # let downloader = Downloader::builder(libraries, "output").build().await?;
    /// downloader.embed_thumbnail_file("song.mp3", "cover.jpg").await?;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn embed_thumbnail_file(
        &self,
        media_path: impl AsRef<Path>,
        thumbnail_path: impl AsRef<Path>,
    ) -> crate::error::Result<()> {
        let metadata_manager = crate::metadata::MetadataManager::with_ffmpeg_path(&self.libraries.ffmpeg);
        metadata_manager
            .add_thumbnail_to_file(media_path.as_ref(), thumbnail_path.as_ref())
            .await
    }

    /// Embeds a thumbnail image from raw in-memory bytes into a media file's metadata.
    ///
    /// The image format is automatically detected from magic bytes (`.jpg`, `.png`, `.webp`, `.gif`).
    /// A temporary file is written in the OS temp directory and automatically removed upon completion.
    ///
    /// # Arguments
    ///
    /// * `media_path` - Path to the media file to embed the thumbnail into
    /// * `image_bytes` - Raw bytes of the image
    ///
    /// # Errors
    ///
    /// Returns an error if the media file cannot be modified, or if writing tags fails.
    ///
    /// # Examples
    ///
    /// ```rust,no_run
    /// # use yt_dlp::Downloader;
    /// # use yt_dlp::client::deps::Libraries;
    /// # use std::path::PathBuf;
    /// # #[tokio::main]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let libraries = Libraries::new(PathBuf::from("libs/yt-dlp"), PathBuf::from("libs/ffmpeg"));
    /// # let downloader = Downloader::builder(libraries, "output").build().await?;
    /// let image_bytes = tokio::fs::read("cover.jpg").await?;
    /// downloader.embed_thumbnail_bytes("song.mp3", &image_bytes).await?;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn embed_thumbnail_bytes(
        &self,
        media_path: impl AsRef<Path>,
        image_bytes: &[u8],
    ) -> crate::error::Result<()> {
        let ext = crate::utils::fs::detect_image_extension(image_bytes);
        let temp_guard = crate::utils::fs::create_temp_file("thumb_bytes", ext);
        tokio::fs::write(temp_guard.path(), image_bytes).await.map_err(|e| {
            crate::error::Error::io_with_path("writing thumbnail bytes to temp file", temp_guard.path(), e)
        })?;

        let metadata_manager = crate::metadata::MetadataManager::with_ffmpeg_path(&self.libraries.ffmpeg);
        metadata_manager
            .add_thumbnail_to_file(media_path.as_ref(), temp_guard.path())
            .await
    }

    /// Fetch the audio stream, download it and returns its path.
    ///
    /// # Arguments
    ///
    /// * `video` - The `Video` metadata struct.
    /// * `output` - The output filename/path relative to the download directory.
    ///
    /// # Returns
    ///
    /// The path to the downloaded file.
    pub async fn download_audio_stream(&self, video: &Video, output: impl AsRef<str>) -> crate::error::Result<PathBuf> {
        let output_path = self.output_dir.join(output.as_ref());
        self.download_audio_stream_to_path(video, &output_path).await
    }

    /// Fetch the audio stream, download it to a specific path.
    ///
    /// # Arguments
    ///
    /// * `video` - The `Video` metadata struct.
    /// * `output` - The absolute or relative path to save the audio to.
    ///
    /// # Returns
    ///
    /// The path to the downloaded file.
    pub async fn download_audio_stream_to_path(
        &self,
        video: &Video,
        output: impl Into<PathBuf>,
    ) -> crate::error::Result<PathBuf> {
        tracing::debug!(title = video.title, "📥 Downloading audio stream");

        let best_audio = video.best_audio_format().ok_or_else(|| Error::FormatNotAvailable {
            video_id: video.id.clone(),
            format_type: FormatType::Audio,
            available_formats: video.formats.iter().map(|f| f.format_id.clone()).collect(),
        })?;

        self.download_format_to_path(best_audio, output).await
    }

    /// Downloads a format.
    ///
    /// # Arguments
    ///
    /// * `format` - The format to download.
    /// * `output` - The output filename/path relative to the download directory.
    ///
    /// # Returns
    ///
    /// The path to the downloaded file.
    pub async fn download_format(&self, format: &Format, output: impl AsRef<str>) -> crate::error::Result<PathBuf> {
        let output_path = self.output_dir.join(output.as_ref());
        self.download_format_to_path(format, &output_path).await
    }

    /// Downloads a format to a specific path.
    ///
    /// # Arguments
    ///
    /// * `format` - The format to download.
    /// * `output` - The absolute or relative path to save the format to.
    ///
    /// # Returns
    ///
    /// The path to the downloaded file.
    pub async fn download_format_to_path(
        &self,
        format: &Format,
        output: impl Into<PathBuf>,
    ) -> crate::error::Result<PathBuf> {
        tracing::debug!(format_id = format.format_id, "📥 Downloading format");

        let output_path = output.into();

        self.fetch_format(format, &output_path, TransferOptions::default())
            .await?;

        // Only for standalone formats: the others are to be combined later
        self.add_metadata_if_needed(&output_path, format).await?;
        Ok(output_path)
    }
}
