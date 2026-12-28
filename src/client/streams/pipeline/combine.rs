use std::path::{Path, PathBuf};
use std::time::Instant;

use super::mux::{MuxInputs, MuxRequest};
use crate::error::{Error, Result};
use crate::events::{DownloadEvent, PostProcessOperation};
use crate::model::Video;
use crate::model::format::Format;
use crate::utils::fs::{TempFileGuard, create_temp_path};
use crate::utils::validation::sanitize_filename;
use crate::{DownloadPriority, Downloader};

impl Downloader {
    /// Downloads a video and splits it into one file per chapter using FFmpeg stream copy.
    ///
    /// Downloads the full video first. Chapters are not re-encoded.
    ///
    /// # Arguments
    ///
    /// * `video` - Video metadata including the chapter list.
    /// * `output_dir` - Directory to write chapter files into.
    ///
    /// # Errors
    ///
    /// Returns an error if the video has no chapters, the download fails, or any
    /// chapter extraction fails.
    ///
    /// # Returns
    ///
    /// A list of paths to the created chapter files, in chapter order.
    pub async fn split_by_chapters(
        &self,
        video: &Video,
        output_dir: impl AsRef<std::path::Path>,
    ) -> crate::error::Result<Vec<PathBuf>> {
        if video.chapters.is_empty() {
            return Err(Error::invalid_partial_range("video has no chapters to split"));
        }

        let output_dir = output_dir.as_ref();
        tokio::fs::create_dir_all(output_dir)
            .await
            .map_err(|e| Error::io_with_path("creating chapter output directory", output_dir, e))?;

        let source = TempFileGuard::new(create_temp_path(&output_dir.join("full"), "mp4"));
        self.download_video_to_path(video, source.path()).await?;

        let operation = PostProcessOperation::SplitChapters {
            source_path: source.path().to_path_buf(),
            chapter_count: video.chapters.len(),
        };
        let start = Instant::now();
        self.emit_event(DownloadEvent::PostProcessStarted {
            input_path: source.path().to_path_buf(),
            operation: operation.clone(),
        });

        let result = self.extract_chapters(video, source.path(), output_dir).await;
        let input_path = source.path().to_path_buf();
        self.emit_event(match &result {
            Ok(_) => DownloadEvent::PostProcessCompleted {
                input_path,
                output_path: output_dir.to_path_buf(),
                operation,
                duration: start.elapsed(),
            },
            Err(e) => DownloadEvent::PostProcessFailed {
                input_path,
                operation,
                error: e.to_string(),
            },
        });
        result
    }

    /// Writes one file per chapter of `source`.
    async fn extract_chapters(&self, video: &Video, source: &Path, output_dir: &Path) -> Result<Vec<PathBuf>> {
        let mut paths = Vec::with_capacity(video.chapters.len());
        for (i, chapter) in video.chapters.iter().enumerate() {
            let title = sanitize_filename(chapter.title.as_deref().unwrap_or("chapter"));
            let path = output_dir.join(format!("{:02}_{title}.mp4", i + 1));
            tracing::debug!(chapter_index = i, path = ?path, "✂️ Extracting chapter");

            self.extract_time_range(source, &path, (chapter.start_time, chapter.end_time))
                .await?;
            paths.push(path);
        }
        Ok(paths)
    }

    /// Downloads two separate format streams (video + audio) and combines them with ffmpeg.
    ///
    /// This is useful when you want to manually select specific video and audio formats
    /// and have them merged into a single output file.
    ///
    /// # Arguments
    ///
    /// * `video_format` - The video format to download.
    /// * `audio_format` - The audio format to download.
    /// * `output_path` - The path to save the combined file to.
    ///
    /// # Returns
    ///
    /// The path to the combined output file.
    pub async fn download_and_combine_formats(
        &self,
        video_format: &Format,
        audio_format: &Format,
        output_path: &Path,
    ) -> crate::error::Result<PathBuf> {
        let video = match &video_format.video_id {
            Some(id) => self.get_video_by_id(id).await,
            None => None,
        };
        let request = MuxRequest {
            video: video.as_ref(),
            video_format,
            audio_format: Some(audio_format),
            clip: None,
            priority: DownloadPriority::Normal,
            on_progress: None,
        };
        self.download_and_mux(request, output_path).await?;
        Ok(output_path.to_path_buf())
    }

    /// Combines the audio and video files into a single file.
    /// Be careful, this function may take a while to execute.
    ///
    /// # Arguments
    ///
    /// * `audio_file` - The name of the audio file to combine.
    /// * `video_file` - The name of the video file to combine.
    /// * `output_file` - The name of the output file.
    ///
    /// # Errors
    ///
    /// This function will return an error if the audio and video files could not be combined.
    ///
    /// # Examples
    ///
    /// ```rust,no_run
    /// # use yt_dlp::Downloader;
    /// # use std::path::PathBuf;
    /// # use yt_dlp::client::deps::Libraries;
    /// # use yt_dlp::VideoSelection;
    /// # #[tokio::main]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let libraries_dir = PathBuf::from("libs");
    /// # let output_dir = PathBuf::from("output");
    /// # let yt_dlp = libraries_dir.join("yt-dlp");
    /// # let ffmpeg = libraries_dir.join("ffmpeg");
    /// # let libraries = Libraries::new(yt_dlp, ffmpeg);
    /// let downloader = Downloader::builder(libraries, output_dir).build().await?;
    ///
    /// let url = String::from("https://www.youtube.com/watch?v=gXtp6C-3JKo");
    /// let video = downloader.fetch_video_infos(url).await?;
    ///
    /// let audio_format = video.best_audio_format().unwrap();
    /// let audio_path = downloader
    ///     .download_format(&audio_format, "audio-stream.mp3")
    ///     .await?;
    ///
    /// let video_format = video.worst_video_format().unwrap();
    /// let format_path = downloader
    ///     .download_format(&video_format, "video-stream.mp4")
    ///     .await?;
    ///
    /// let output_path = downloader
    ///     .combine_audio_and_video("audio-stream.mp3", "video-stream.mp4", "my-output.mp4")
    ///     .await?;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn combine_audio_and_video(
        &self,
        audio_file: impl AsRef<str>,
        video_file: impl AsRef<str>,
        output_file: impl AsRef<str>,
    ) -> Result<PathBuf> {
        let audio_path = self.output_dir.join(audio_file.as_ref());
        let video_path = self.output_dir.join(video_file.as_ref());
        let output_path = self.output_dir.join(output_file.as_ref());
        self.combine_audio_and_video_to_path(&audio_path, &video_path, &output_path)
            .await
    }

    /// Combines audio and video files into a single file at a specific path.
    ///
    /// Unlike [`combine_audio_and_video`](Self::combine_audio_and_video), this method uses
    /// the exact paths specified, ignoring the configured `output_dir`.
    ///
    /// # Arguments
    ///
    /// * `audio_file` - The full path to the audio file.
    /// * `video_file` - The full path to the video file.
    /// * `output_file` - The full path for the combined output file.
    pub async fn combine_audio_and_video_to_path(
        &self,
        audio_file: impl Into<PathBuf>,
        video_file: impl Into<PathBuf>,
        output_file: impl Into<PathBuf>,
    ) -> Result<PathBuf> {
        let audio_path = audio_file.into();
        let video_path = video_file.into();
        let output_path = output_file.into();

        tracing::info!(
            audio_path = ?audio_path,
            video_path = ?video_path,
            output_path = ?output_path,
            "🎬 Combining audio and video"
        );

        let inputs = MuxInputs {
            video_path: &video_path,
            audio_path: Some(&audio_path),
            audio_codec: None,
            metadata: None,
            clip: None,
        };
        self.mux(inputs, &output_path).await?;
        Ok(output_path)
    }
}
