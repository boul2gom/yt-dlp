use std::path::PathBuf;

use super::pipeline::mux::{MuxRequest, select_streams};
use crate::client::download_builder::needs_conversion;
use crate::client::streams::selection::VideoSelection;
use crate::error::{Error, Result};
use crate::model::Video;
use crate::model::format::FormatType;
use crate::model::selector::{AudioCodecPreference, AudioQuality, VideoCodecPreference, VideoQuality};
use crate::{DownloadPriority, Downloader};

impl Downloader {
    /// Downloads a video (video + audio combined) with the specified quality preferences.
    ///
    /// # Arguments
    ///
    /// * `video` - The pre-fetched `Video` metadata.
    /// * `output` - The name of the output file.
    /// * `video_quality` - The desired video quality.
    /// * `video_codec` - The preferred video codec.
    /// * `audio_quality` - The desired audio quality.
    /// * `audio_codec` - The preferred audio codec.
    ///
    /// # Returns
    ///
    /// The path to the downloaded video file.
    ///
    /// # Example
    ///
    /// ```rust,no_run
    /// # use yt_dlp::Downloader;
    /// # use std::path::PathBuf;
    /// # use yt_dlp::client::deps::Libraries;
    /// # use yt_dlp::model::{VideoQuality, VideoCodecPreference, AudioQuality, AudioCodecPreference};
    /// # #[tokio::main]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let libraries = Libraries::new(PathBuf::from("libs/yt-dlp"), PathBuf::from("libs/ffmpeg"));
    /// # let downloader = Downloader::builder(libraries, "output").build().await?;
    /// let video = downloader.fetch_video_infos("https://www.youtube.com/watch?v=gXtp6C-3JKo").await?;
    ///
    /// let path = downloader.download_video_with_quality(
    ///     &video,
    ///     "my-video.mp4",
    ///     VideoQuality::High,
    ///     VideoCodecPreference::VP9,
    ///     AudioQuality::High,
    ///     AudioCodecPreference::Opus,
    /// ).await?;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn download_video_with_quality(
        &self,
        video: &Video,
        output: impl AsRef<str>,
        video_quality: VideoQuality,
        video_codec: VideoCodecPreference,
        audio_quality: AudioQuality,
        audio_codec: AudioCodecPreference,
    ) -> Result<PathBuf> {
        let output_path = self.output_dir.join(output.as_ref());
        self.download_video_with_quality_to_path(
            video,
            output_path,
            video_quality,
            video_codec,
            audio_quality,
            audio_codec,
        )
        .await
    }

    /// Downloads a video with quality preferences to a specific path.
    ///
    /// Unlike [`download_video_with_quality`](Self::download_video_with_quality),
    /// this method writes the file to the exact path specified, ignoring the configured `output_dir`.
    ///
    /// # Arguments
    ///
    /// * `video` - The pre-fetched `Video` metadata.
    /// * `output` - The full path where the file will be saved.
    /// * `video_quality` - The desired video quality.
    /// * `video_codec` - The preferred video codec.
    /// * `audio_quality` - The desired audio quality.
    /// * `audio_codec` - The preferred audio codec.
    pub async fn download_video_with_quality_to_path(
        &self,
        video: &Video,
        output: impl Into<PathBuf>,
        video_quality: VideoQuality,
        video_codec: VideoCodecPreference,
        audio_quality: AudioQuality,
        audio_codec: AudioCodecPreference,
    ) -> Result<PathBuf> {
        let output_path: PathBuf = output.into();
        let (video_format, audio_format) = select_streams(
            video,
            &output_path,
            (video_quality, video_codec),
            (audio_quality, audio_codec),
        )?;

        let request = MuxRequest {
            video: Some(video),
            video_format,
            audio_format,
            clip: None,
            priority: DownloadPriority::Normal,
            on_progress: None,
        };
        self.download_and_mux(request, &output_path).await?;
        Ok(output_path)
    }

    /// Downloads a video stream (video-only) with the specified quality preferences.
    ///
    /// # Arguments
    ///
    /// * `video` - The pre-fetched `Video` metadata.
    /// * `output` - The name of the output file.
    /// * `quality` - The desired video quality.
    /// * `codec` - The preferred video codec.
    ///
    /// # Returns
    ///
    /// The path to the downloaded video file.
    ///
    /// # Example
    ///
    /// ```rust,no_run
    /// # use yt_dlp::Downloader;
    /// # use std::path::PathBuf;
    /// # use yt_dlp::client::deps::Libraries;
    /// # use yt_dlp::model::{VideoQuality, VideoCodecPreference};
    /// # #[tokio::main]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let libraries = Libraries::new(PathBuf::from("libs/yt-dlp"), PathBuf::from("libs/ffmpeg"));
    /// # let downloader = Downloader::builder(libraries, "output").build().await?;
    /// let video = downloader.fetch_video_infos("https://www.youtube.com/watch?v=gXtp6C-3JKo").await?;
    ///
    /// // Download a medium quality video with AVC1 codec
    /// let video_path = downloader.download_video_stream_with_quality(
    ///     &video,
    ///     "video-only.mp4",
    ///     VideoQuality::Medium,
    ///     VideoCodecPreference::AVC1
    /// ).await?;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn download_video_stream_with_quality(
        &self,
        video: &Video,
        output: impl AsRef<str>,
        quality: VideoQuality,
        codec: VideoCodecPreference,
    ) -> Result<PathBuf> {
        let output_path = self.output_dir.join(output.as_ref());
        self.download_video_stream_with_quality_to_path(video, output_path, quality, codec)
            .await
    }

    /// Downloads a video stream with quality preferences to a specific path.
    ///
    /// Unlike [`download_video_stream_with_quality`](Self::download_video_stream_with_quality),
    /// this method writes the file to the exact path specified, ignoring the configured `output_dir`.
    ///
    /// # Arguments
    ///
    /// * `video` - The pre-fetched `Video` metadata.
    /// * `output` - The full path where the file will be saved.
    /// * `quality` - The desired video quality.
    /// * `codec` - The preferred video codec.
    pub async fn download_video_stream_with_quality_to_path(
        &self,
        video: &Video,
        output: impl Into<PathBuf>,
        quality: VideoQuality,
        codec: VideoCodecPreference,
    ) -> Result<PathBuf> {
        let format = video
            .select_video_format(quality, codec)
            .ok_or_else(|| Error::FormatNotAvailable {
                video_id: video.id.clone(),
                format_type: FormatType::Video,
                available_formats: video.formats.iter().map(|f| f.format_id.clone()).collect(),
            })?;
        self.download_format_to_path(format, output).await
    }

    /// Downloads an audio stream with the specified quality preferences.
    ///
    /// # Arguments
    ///
    /// * `video` - The pre-fetched `Video` metadata.
    /// * `output` - The name of the output file.
    /// * `quality` - The desired audio quality.
    /// * `codec` - The preferred audio codec.
    ///
    /// # Returns
    ///
    /// The path to the downloaded audio file.
    ///
    /// # Example
    ///
    /// ```rust,no_run
    /// # use yt_dlp::Downloader;
    /// # use std::path::PathBuf;
    /// # use yt_dlp::client::deps::Libraries;
    /// # use yt_dlp::model::{AudioQuality, AudioCodecPreference};
    /// # #[tokio::main]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let libraries = Libraries::new(PathBuf::from("libs/yt-dlp"), PathBuf::from("libs/ffmpeg"));
    /// # let downloader = Downloader::builder(libraries, "output").build().await?;
    /// let video = downloader.fetch_video_infos("https://www.youtube.com/watch?v=gXtp6C-3JKo").await?;
    ///
    /// let audio_path = downloader.download_audio_stream_with_quality(
    ///     &video,
    ///     "audio-only.mp3",
    ///     AudioQuality::High,
    ///     AudioCodecPreference::Opus
    /// ).await?;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn download_audio_stream_with_quality(
        &self,
        video: &Video,
        output: impl AsRef<str>,
        quality: AudioQuality,
        codec: AudioCodecPreference,
    ) -> Result<PathBuf> {
        let output_path = self.output_dir.join(output.as_ref());
        self.download_audio_stream_with_quality_to_path(video, output_path, quality, codec)
            .await
    }

    /// Downloads an audio stream with quality preferences to a specific path.
    ///
    /// The sound is converted if the site does not offer the audio file type that `output` asks for.
    ///
    /// Unlike [`download_audio_stream_with_quality`](Self::download_audio_stream_with_quality),
    /// this method writes the file to the exact path specified, ignoring the configured `output_dir`.
    ///
    /// # Arguments
    ///
    /// * `video` - The pre-fetched `Video` metadata.
    /// * `output` - The full path where the file will be saved.
    /// * `quality` - The desired audio quality.
    /// * `codec` - The preferred audio codec.
    pub async fn download_audio_stream_with_quality_to_path(
        &self,
        video: &Video,
        output: impl Into<PathBuf>,
        quality: AudioQuality,
        codec: AudioCodecPreference,
    ) -> Result<PathBuf> {
        let output: PathBuf = output.into();
        let format = video
            .select_audio_format(quality, codec.clone())
            .ok_or_else(|| Error::FormatNotAvailable {
                video_id: video.id.clone(),
                format_type: FormatType::Audio,
                available_formats: video.formats.iter().map(|f| f.format_id.clone()).collect(),
            })?;
        if !needs_conversion(&output, format) {
            return self.download_format_to_path(format, output).await;
        }

        // The builder resolves relative paths against the output directory
        let output =
            std::path::absolute(&output).map_err(|e| Error::io_with_path("resolve output path", &output, e))?;
        self.download(video, output)
            .audio_quality(quality)
            .audio_codec(codec)
            .audio_only()
            .execute()
            .await
    }
}
