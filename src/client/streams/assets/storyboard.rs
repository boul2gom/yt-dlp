use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use futures_util::future::try_join_all;

use crate::download::manager::EnqueueOptions;
use crate::error::Error;
use crate::model::Video;
use crate::model::format::{Format, FormatType};
use crate::model::selector::StoryboardQuality;
use crate::utils::validation::sanitize_filename;
use crate::{DownloadPriority, Downloader};

impl Downloader {
    /// Downloads all MHTML fragments of a storyboard format.
    ///
    /// Each fragment is a grid of preview images for a contiguous time range.
    /// Files are named `{video_id}_sb_{format_id}_{index}.mhtml` where `video_id` comes
    /// from `format.video_id` when set (populated automatically when fetching via this library).
    ///
    /// # Arguments
    ///
    /// * `format` - A storyboard `Format` obtained via [`VideoSelection::best_storyboard_format`](crate::VideoSelection::best_storyboard_format).
    /// * `output_dir` - Directory where fragment files will be written.
    ///
    /// # Returns
    ///
    /// A vector of paths to the downloaded MHTML fragment files.
    ///
    /// # Errors
    ///
    /// Returns an error if the format is not a storyboard, if fragments are missing, or if any
    /// fragment download fails.
    pub async fn download_storyboard_format(
        &self,
        format: &Format,
        output_dir: impl AsRef<Path>,
    ) -> crate::error::Result<Vec<PathBuf>> {
        let output_dir = output_dir.as_ref();

        if format.format_type() != FormatType::Storyboard {
            return Err(Error::FormatNotAvailable {
                video_id: format.video_id.clone().unwrap_or_default(),
                format_type: FormatType::Storyboard,
                available_formats: vec![format.format_id.clone()],
            });
        }

        self.download_fragments(format, output_dir, DownloadPriority::Normal, None)
            .await
    }

    /// Downloads the fragments of a storyboard. The first failure cancels the others.
    pub(crate) async fn download_fragments(
        &self,
        format: &Format,
        output_dir: &Path,
        priority: DownloadPriority,
        on_progress: Option<Box<dyn Fn(f64) + Send + Sync>>,
    ) -> crate::error::Result<Vec<PathBuf>> {
        let fragments = format.storyboard_info.fragments.as_deref().unwrap_or_default();

        // Both IDs come from the site: they must not lead out of the directory
        let video_id = sanitize_filename(format.video_id.as_deref().unwrap_or(&format.format_id));
        let format_id = sanitize_filename(&format.format_id);
        tracing::debug!(
            video_id,
            format_id,
            count = fragments.len(),
            "🖼️ Downloading storyboard fragments"
        );

        let finished = AtomicUsize::new(0);
        let on_progress = &on_progress;
        let finished = &finished;
        let downloads = fragments.iter().enumerate().map(|(index, fragment)| {
            let path = output_dir.join(format!("{video_id}_sb_{format_id}_{index:04}.mhtml"));
            let request = EnqueueOptions {
                priority,
                http_headers: Some(format.download_info.http_headers.clone()),
                ..EnqueueOptions::default()
            };
            async move {
                self.transfer(&fragment.url, &path, request).await?;
                let done = finished.fetch_add(1, Ordering::Relaxed) + 1;
                if let Some(callback) = on_progress {
                    callback(done as f64 / fragments.len() as f64);
                }
                Ok(path)
            }
        });
        try_join_all(downloads).await
    }

    /// Downloads the storyboard of the requested quality for a video.
    ///
    /// Selects the best or worst storyboard format via [`VideoSelection`](crate::VideoSelection) and delegates
    /// to [`Downloader::download_storyboard_format`].
    ///
    /// # Arguments
    ///
    /// * `video` - The `Video` metadata struct.
    /// * `quality` - [`StoryboardQuality::Best`] for highest resolution, [`StoryboardQuality::Worst`] for lowest.
    /// * `output_dir` - Directory where fragment files will be written.
    ///
    /// # Returns
    ///
    /// A vector of paths to the downloaded MHTML fragment files.
    ///
    /// # Errors
    ///
    /// Returns an error if no storyboard formats are available or if a download fails.
    pub async fn download_storyboard(
        &self,
        video: &Video,
        quality: StoryboardQuality,
        output_dir: impl AsRef<Path>,
    ) -> crate::error::Result<Vec<PathBuf>> {
        tracing::debug!(
            video_id = %video.id,
            quality = ?quality,
            "🖼️ Selecting storyboard format for download"
        );

        let format = match quality {
            StoryboardQuality::Best => video.best_storyboard_format(),
            StoryboardQuality::Worst => video.worst_storyboard_format(),
        }
        .ok_or_else(|| Error::FormatNotAvailable {
            video_id: video.id.clone(),
            format_type: FormatType::Storyboard,
            available_formats: vec![],
        })?;

        self.download_storyboard_format(format, output_dir).await
    }
}
