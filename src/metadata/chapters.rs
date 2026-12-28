//! Chapter metadata support using FFmpeg.
//!
//! This module provides functions to create and embed chapter markers
//! in video files using FFmpeg metadata format.

use std::path::PathBuf;
use std::time::Duration;

use super::{BaseMetadata, MetadataManager};
use crate::error::{Error, Result};
use crate::executor::{FfmpegArgs, run_ffmpeg_with_tempfile};
use crate::model::Video;
use crate::model::chapter::Chapter;
use crate::utils::fs::{TempFileGuard, create_temp_file};
use crate::utils::{try_extension, try_path_str};

/// Maximum time to add chapters to a file.
const CHAPTERS_TIMEOUT: Duration = Duration::from_secs(120);

impl MetadataManager {
    /// Add both regular metadata and chapters to a video file.
    ///
    /// This is a convenience method that combines `add_metadata_with_format` and
    /// `add_chapters_metadata` in a single operation.
    ///
    /// # Arguments
    ///
    /// * `file_path` - Path to the video file
    /// * `video` - The video metadata
    /// * `video_format` - Optional video format for technical metadata
    /// * `audio_format` - Optional audio format for technical metadata
    ///
    /// # Errors
    ///
    /// Returns an error if metadata or chapters cannot be added
    pub async fn add_metadata_with_chapters(
        &self,
        file_path: impl Into<PathBuf>,
        video: &Video,
        video_format: Option<&crate::model::format::Format>,
        audio_format: Option<&crate::model::format::Format>,
    ) -> Result<()> {
        let path: PathBuf = file_path.into();

        tracing::debug!(
            file_path = ?path,
            video_id = %video.id,
            has_chapters = !video.chapters.is_empty(),
            chapter_count = video.chapters.len(),
            has_video_format = video_format.is_some(),
            has_audio_format = audio_format.is_some(),
            "🏷️ Adding metadata with chapters"
        );

        // First add regular metadata
        self.add_metadata_with_format(&path, video, video_format, audio_format)
            .await?;

        // Then add chapters if available
        if !video.chapters.is_empty() {
            self.add_chapters_metadata(&path, &video.chapters).await?;
        }

        tracing::debug!(
            file_path = ?path,
            video_id = %video.id,
            "✅ Metadata with chapters added successfully"
        );

        Ok(())
    }

    /// Add chapters metadata to a video file using FFmpeg.
    ///
    /// This method embeds chapter markers into MP4/MKV/WebM files.
    /// Chapters allow media players to navigate to specific sections of the video.
    ///
    /// # Arguments
    ///
    /// * `file_path` - Path to the video file
    /// * `chapters` - The chapters to embed
    ///
    /// # Errors
    ///
    /// Returns an error if FFmpeg fails or if the file cannot be processed
    ///
    /// # Returns
    ///
    /// Ok(()) if chapters were successfully embedded
    pub async fn add_chapters_metadata(&self, file_path: impl Into<PathBuf>, chapters: &[Chapter]) -> Result<()> {
        let path: PathBuf = file_path.into();

        if chapters.is_empty() {
            tracing::debug!(
                file_path = ?path,
                "🏷️ No chapters to add, skipping"
            );
            return Ok(());
        }

        tracing::debug!(
            file_path = ?path,
            chapter_count = chapters.len(),
            "🏷️ Adding chapters to video file"
        );

        let extension = try_extension(&path)?;
        let metadata_file = create_metadata_file(&[], chapters)?;

        // Keep the global metadata of the file, take the chapters from the second input
        let args = FfmpegArgs::new()
            .input(try_path_str(&path)?)
            .input(try_path_str(metadata_file.path())?)
            .args(["-map", "0:v?", "-map", "0:a?", "-map", "0:s?"])
            .args(["-map_metadata", "0", "-map_chapters", "1"])
            .codec_copy();
        run_ffmpeg_with_tempfile(&self.ffmpeg_path, &path, &extension, args, CHAPTERS_TIMEOUT).await?;

        tracing::debug!(
            file_path = ?path,
            chapter_count = chapters.len(),
            "✅ Chapters added successfully"
        );

        Ok(())
    }

    /// Writes the tags and chapters of a video to a temporary file that FFmpeg can read.
    pub(crate) fn create_combined_metadata_file(video: &Video) -> Result<TempFileGuard> {
        create_metadata_file(&Self::extract_basic_metadata(video), &video.chapters)
    }
}

/// Writes tags and chapters to a temporary file in the `FFMETADATA1` format.
fn create_metadata_file(tags: &[(String, String)], chapters: &[Chapter]) -> Result<TempFileGuard> {
    let mut content = String::from(";FFMETADATA1\n");
    for (key, value) in tags {
        content.push_str(&format!("{key}={}\n", escape(value)));
    }
    for (index, chapter) in chapters.iter().enumerate() {
        let start = (chapter.start_time * 1_000_000.0) as i64;
        let end = (chapter.end_time * 1_000_000.0) as i64;
        let title = chapter
            .title
            .as_deref()
            .map_or_else(|| format!("Chapter {}", index + 1), escape);
        content.push_str(&format!(
            "[CHAPTER]\nTIMEBASE=1/1000000\nSTART={start}\nEND={end}\ntitle={title}\n"
        ));
    }

    let file = create_temp_file("metadata", "txt");
    std::fs::write(file.path(), content).map_err(|e| Error::io_with_path("write metadata file", file.path(), e))?;
    Ok(file)
}

/// Puts a backslash before the special characters of the `FFMETADATA1` format, line breaks included.
fn escape(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for c in value.chars() {
        if matches!(c, '\\' | '=' | ';' | '#' | '\n') {
            escaped.push('\\');
        }
        escaped.push(c);
    }
    escaped
}
