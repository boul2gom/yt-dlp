//! Stream-specific download execution methods for [`DownloadBuilder`]: video, audio, storyboard
//! and thumbnail.

use std::path::PathBuf;
use std::sync::Arc;

use crate::client::download_builder::{DownloadBuilder, needs_conversion, ratio_callback};
use crate::client::streams::pipeline::mux::temp_stream;
use crate::client::streams::selection::VideoSelection;
use crate::download::manager::EnqueueOptions;
use crate::error::Result;
use crate::model::Video;
use crate::model::format::{Format, FormatType};
use crate::model::selector::{
    AudioCodecPreference, AudioQuality, StoryboardQuality, ThumbnailQuality, VideoCodecPreference, VideoQuality,
};
use crate::utils::create_parent_dir;

impl<'a> DownloadBuilder<'a> {
    /// Executes the download for the video stream only.
    ///
    /// # Errors
    ///
    /// Returns an error if the video stream fetch fails.
    ///
    /// # Returns
    ///
    /// The path to the downloaded video stream file.
    pub async fn execute_video_stream(self) -> Result<PathBuf> {
        let video_quality = self.video_quality.unwrap_or(VideoQuality::Best);
        let video_codec = self.video_codec.clone().unwrap_or(VideoCodecPreference::Any);

        tracing::debug!(
            video_id = %self.video.id,
            output = ?self.output,
            video_quality = ?video_quality,
            video_codec = ?video_codec,
            priority = ?self.priority,
            has_progress_callback = self.progress_callback.is_some(),
            has_partial_range = self.partial_range.is_some(),
            "📥 Executing video stream download"
        );

        let video_format = self
            .video
            .select_video_format(video_quality, video_codec)
            .ok_or_else(|| Self::format_not_available(self.video, FormatType::Video))?;

        self.download_stream(video_format).await
    }

    /// Executes the download for the audio stream only.
    ///
    /// # Errors
    ///
    /// Returns an error if the audio stream fetch fails.
    ///
    /// # Returns
    ///
    /// The path to the downloaded audio stream file.
    pub async fn execute_audio_stream(self) -> Result<PathBuf> {
        let audio_quality = self.audio_quality.unwrap_or(AudioQuality::Best);
        let audio_codec = self.audio_codec.clone().unwrap_or(AudioCodecPreference::Any);

        tracing::debug!(
            video_id = %self.video.id,
            output = ?self.output,
            audio_quality = ?audio_quality,
            audio_codec = ?audio_codec,
            priority = ?self.priority,
            has_progress_callback = self.progress_callback.is_some(),
            has_partial_range = self.partial_range.is_some(),
            "📥 Executing audio stream download"
        );

        let audio_format = self
            .video
            .select_audio_format(audio_quality, audio_codec)
            .ok_or_else(|| Self::format_not_available(self.video, FormatType::Audio))?;

        if needs_conversion(&self.output, audio_format) {
            return self.execute_audio_only().await;
        }
        self.download_stream(audio_format).await
    }

    /// Downloads a single format, cut to the requested part if there is one.
    async fn download_stream(mut self, format: &Format) -> Result<PathBuf> {
        let output = self.output_path();
        let clip = self.clip()?;
        let callback = self.progress_callback.take().map(Arc::from);
        let options = self.transfer_options(callback);
        create_parent_dir(&output).await?;

        let Some(clip) = clip else {
            self.downloader.fetch_format(format, &output, options).await?;
            return Ok(output);
        };
        let source = temp_stream(&output, format);
        self.downloader
            .fetch_stream(format, source.path(), Some(clip), options)
            .await?;
        self.downloader.extract_time_range(source.path(), &output, clip).await?;
        Ok(output)
    }

    /// Executes the download for the storyboard.
    ///
    /// # Errors
    ///
    /// Returns an error if a fragment download fails.
    ///
    /// # Returns
    ///
    /// Returns a vector of paths for the downloaded fragments.
    pub async fn execute_storyboard(self) -> Result<Vec<PathBuf>> {
        let quality = self.storyboard_quality.unwrap_or(StoryboardQuality::Best);

        tracing::debug!(
            video_id = %self.video.id,
            output_dir = ?self.output,
            quality = ?quality,
            priority = ?self.priority,
            has_progress_callback = self.progress_callback.is_some(),
            "📥 Executing storyboard download"
        );

        let format =
            self.video
                .select_storyboard_format(quality)
                .ok_or_else(|| crate::error::Error::FormatNotAvailable {
                    video_id: self.video.id.clone(),
                    format_type: FormatType::Storyboard,
                    available_formats: vec![],
                })?;

        let output_dir = self.output_path();
        self.downloader
            .download_fragments(format, &output_dir, self.priority, self.progress_callback)
            .await
    }

    /// Executes the download for the thumbnail.
    ///
    /// # Errors
    ///
    /// Returns an error if the thumbnail stream fetch fails.
    ///
    /// # Returns
    ///
    /// The path to the downloaded thumbnail file.
    pub async fn execute_thumbnail(self) -> Result<PathBuf> {
        let quality = self.thumbnail_quality.unwrap_or(ThumbnailQuality::Best);

        tracing::debug!(
            video_id = %self.video.id,
            output = ?self.output,
            quality = ?quality,
            priority = ?self.priority,
            has_progress_callback = self.progress_callback.is_some(),
            "📥 Executing thumbnail download"
        );

        let thumbnail = self
            .video
            .select_thumbnail(quality)
            .ok_or_else(|| crate::error::Error::NoThumbnail {
                video_id: self.video.id.clone(),
            })?;

        let http_headers = self
            .downloader
            .user_agent
            .clone()
            .map(crate::model::format::HttpHeaders::browser_defaults);

        let output = self.output_path();
        let request = EnqueueOptions {
            priority: self.priority,
            progress_callback: self
                .progress_callback
                .map(|callback| ratio_callback(Arc::from(callback))),
            http_headers,
            ..EnqueueOptions::default()
        };
        self.downloader.transfer(&thumbnail.url, &output, request).await?;
        Ok(output)
    }

    pub(super) fn format_not_available(video: &Video, format_type: FormatType) -> crate::error::Error {
        crate::error::Error::FormatNotAvailable {
            video_id: video.id.clone(),
            format_type,
            available_formats: video.formats.iter().map(|f| f.format_id.clone()).collect(),
        }
    }
}
