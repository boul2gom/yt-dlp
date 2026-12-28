use std::collections::HashSet;
use std::path::{Path, PathBuf};

use futures_util::stream::{FuturesUnordered, StreamExt};
use tokio_util::task::AbortOnDropHandle;

use crate::Downloader;
use crate::error::Error;
use crate::model::playlist::{Playlist, PlaylistDownloadProgress, PlaylistEntry};
use crate::utils::validation::sanitize_filename;

/// Container of the files produced for playlist items.
const PLAYLIST_ITEM_EXTENSION: &str = "mp4";

/// Names the file of each entry from the pattern.
///
/// Remote values are sanitized: a title or an ID must not be able to choose the directory.
///
/// Entries that would get the same name are numbered (`Title (2).mp4`), otherwise they would
/// overwrite each other.
fn playlist_filenames(pattern: &str, entries: &[PlaylistEntry]) -> Vec<String> {
    let mut used = HashSet::new();
    entries
        .iter()
        .enumerate()
        .map(|(position, entry)| {
            let title = if entry.title.is_empty() {
                &entry.id
            } else {
                &entry.title
            };
            let name = pattern
                .replace("%(playlist_index)s", &entry.index.unwrap_or(position + 1).to_string())
                .replace("%(title)s", &sanitize_filename(title))
                .replace("%(id)s", &sanitize_filename(&entry.id))
                .replace("%(ext)s", PLAYLIST_ITEM_EXTENSION);

            // Lowercase because macOS and Windows ignore the case of file names
            let mut unique = name.clone();
            let mut number = 2;
            while !used.insert(unique.to_lowercase()) {
                unique = with_number(&name, number);
                number += 1;
            }
            unique
        })
        .collect()
}

/// Adds a number to a file name, before its extension.
fn with_number(name: &str, number: usize) -> String {
    let path = Path::new(name);
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let extension = path
        .extension()
        .map_or(String::new(), |extension| format!(".{}", extension.to_string_lossy()));
    path.with_file_name(format!("{stem} ({number}){extension}"))
        .to_string_lossy()
        .into_owned()
}

impl Downloader {
    /// Fetches playlist information from a URL.
    ///
    /// # Arguments
    ///
    /// * `url` - The URL of the playlist.
    ///
    /// # Returns
    ///
    /// A `Playlist` struct containing metadata about the playlist and its videos.
    ///
    /// # Errors
    ///
    /// Returns an error if the playlist cannot be fetched or parsed.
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
    /// let playlist = downloader.fetch_playlist_infos("https://www.youtube.com/playlist?list=PLrAXtmErZgOeiKm4sgNOknGvNjby9efdf").await?;
    /// println!("Playlist title: {}", playlist.title);
    /// # Ok(())
    /// # }
    /// ```
    pub async fn fetch_playlist_infos(&self, url: impl AsRef<str>) -> crate::error::Result<Playlist> {
        let url_str = url.as_ref();
        tracing::info!(url = url_str, "📋 Fetching playlist information");

        // Check if the playlist is in the cache
        #[cfg(cache)]
        if let Some(cache) = &self.cache
            && let Some(playlist) = cache.playlists.get(url_str).await.ok().flatten()
        {
            tracing::debug!(url = url_str, "🔍 Using cached playlist information");
            return Ok(playlist);
        }

        // Delegate to the extractor
        let extractor = self.get_extractor(url_str);
        tracing::debug!(extractor = %extractor.name(), "📡 Fetching playlist information from extractor");

        let start = std::time::Instant::now();
        let result = extractor.fetch_playlist(url_str).await;
        let duration = start.elapsed();

        let mut playlist = match result {
            Ok(p) => {
                tracing::debug!(
                    url = url_str,
                    playlist_id = %p.id,
                    entry_count = p.entry_count(),
                    duration = ?duration,
                    "✅ Playlist information fetched"
                );

                self.emit_event(crate::events::DownloadEvent::PlaylistFetched {
                    url: url_str.to_string(),
                    playlist: p.clone(),
                    duration,
                });

                p
            }
            Err(e) => {
                tracing::debug!(
                    url = url_str,
                    error = %e,
                    duration = ?duration,
                    "📋 Playlist information fetch failed"
                );

                self.emit_event(crate::events::DownloadEvent::PlaylistFetchFailed {
                    url: url_str.to_string(),
                    error: e.to_string(),
                    duration,
                });

                return Err(e);
            }
        };

        // Store the URL in the playlist for caching purposes
        playlist.url = Some(url_str.to_string());

        // Cache the playlist if caching is enabled
        #[cfg(cache)]
        if let Some(cache) = &self.cache {
            tracing::debug!(url = url_str, "🔍 Caching playlist information");

            if let Err(_e) = cache.playlists.put(url_str.to_string(), playlist.clone()).await {
                tracing::warn!(error = %_e, "Failed to cache playlist information");
            }
        }

        tracing::info!(
            playlist_id = playlist.id,
            count = playlist.entry_count(),
            "✅ Playlist fetched"
        );

        Ok(playlist)
    }

    /// Downloads all videos from a playlist.
    ///
    /// This method uses the `download_playlist_parallel` method internally with default concurrency settings.
    ///
    /// # Arguments
    ///
    /// * `playlist` - The `Playlist` metadata struct.
    /// * `output_pattern` - pattern for output filenames (e.g., "%(title)s.%(ext)s").
    ///
    /// # Returns
    ///
    /// A vector of paths to the downloaded video files.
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
    /// let playlist = downloader.fetch_playlist_infos("https://www.youtube.com/playlist?list=PLrAXtmErZgOeiKm4sgNOknGvNjby9efdf.").await?;
    ///
    /// // Download all videos in the playlist
    /// let paths = downloader.download_playlist(&playlist, "%(title)s.%(ext)s").await?;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn download_playlist(
        &self,
        playlist: &Playlist,
        output_pattern: impl AsRef<str>,
    ) -> crate::error::Result<Vec<PathBuf>> {
        tracing::info!(
            playlist_id = playlist.id,
            count = playlist.entry_count(),
            "📋 Downloading playlist"
        );

        // Use None to let download_playlist_parallel use its default concurrent limit
        // The limit is already configured in the download manager based on the speed profile
        let max_concurrent = None;

        // Use parallel download mode by default for better performance
        let results = self
            .download_playlist_parallel(playlist, output_pattern, max_concurrent)
            .await?;

        // Convert results to a simple Vec<PathBuf>, filtering out errors
        // and collecting only successful downloads
        let mut downloaded_files = Vec::new();
        let mut errors = Vec::new();

        for (video_idx, result) in results.into_iter().enumerate() {
            match result {
                Ok(path) => downloaded_files.push(path),
                Err(e) => {
                    tracing::error!(index = video_idx, error = %e, "Failed to download video");
                    errors.push(e);
                }
            }
        }

        // If there were any errors, return the first one
        // (to maintain backward compatibility with the previous sequential behavior)
        if !errors.is_empty()
            && downloaded_files.is_empty()
            && let Some(e) = errors.into_iter().next()
        {
            return Err(e);
        }

        tracing::info!(
            downloaded = downloaded_files.len(),
            total = playlist.entry_count(),
            playlist_id = playlist.id,
            "✅ Playlist download completed"
        );

        Ok(downloaded_files)
    }

    /// Downloads all videos from a playlist in parallel.
    ///
    /// # Arguments
    ///
    /// * `playlist` - The `Playlist` metadata struct.
    /// * `output_pattern` - pattern for output filenames.
    /// * `max_concurrent` - Optional limit on concurrent downloads (defaults to 3).
    ///
    /// # Returns
    ///
    /// A vector of Results, each containing the path to a downloaded video or an error.
    pub async fn download_playlist_parallel(
        &self,
        playlist: &Playlist,
        output_pattern: impl AsRef<str>,
        max_concurrent: Option<usize>,
    ) -> crate::error::Result<Vec<crate::error::Result<PathBuf>>> {
        self.download_playlist_parallel_with_progress::<fn(PlaylistDownloadProgress)>(
            playlist,
            output_pattern,
            max_concurrent,
            None,
        )
        .await
    }

    /// Downloads all videos from a playlist in parallel with progress tracking.
    ///
    /// # Arguments
    ///
    /// * `playlist` - The `Playlist` metadata struct.
    /// * `output_pattern` - pattern for output filenames.
    /// * `max_concurrent` - Optional limit on concurrent downloads.
    /// * `progress_callback` - Optional closure called with `PlaylistDownloadProgress` updates.
    ///
    /// # Returns
    ///
    /// A vector of Results, each containing the path to a downloaded video or an error.
    pub async fn download_playlist_parallel_with_progress<F>(
        &self,
        playlist: &Playlist,
        output_pattern: impl AsRef<str>,
        max_concurrent: Option<usize>,
        progress_callback: Option<F>,
    ) -> crate::error::Result<Vec<crate::error::Result<PathBuf>>>
    where
        F: Fn(PlaylistDownloadProgress) + Send + Sync + 'static,
    {
        let max_concurrent = max_concurrent
            .unwrap_or_else(|| {
                self.download_manager
                    .speed_profile()
                    .max_playlist_concurrent_downloads()
            })
            .max(1);
        tracing::debug!(
            playlist_id = playlist.id,
            count = playlist.entry_count(),
            max_concurrent = max_concurrent,
            "📋 Downloading playlist in parallel"
        );

        let total_videos = playlist.entry_count();
        let mut completed = 0usize;
        let mut results = Vec::new();
        let mut tasks = FuturesUnordered::new();
        let filenames = playlist_filenames(output_pattern.as_ref(), &playlist.entries);
        let mut entry_iter = playlist.entries.iter().zip(filenames).enumerate();

        let playlist_start = std::time::Instant::now();

        loop {
            // Check for cancellation before spawning new tasks
            if self.cancellation_token.is_cancelled() {
                tracing::info!(playlist_id = %playlist.id, "🛑 Playlist download cancelled");
                break;
            }

            // Spawn tasks up to max_concurrent limit
            while tasks.len() < max_concurrent {
                let Some((position, (entry, filename))) = entry_iter.next() else {
                    break;
                };

                if !entry.is_available() {
                    completed += 1;
                    let result = self.reject_unavailable_playlist_entry(entry, playlist, completed, &progress_callback);
                    results.push((position, result));
                    continue;
                }

                let download = self.spawn_playlist_download_task(entry, filename, playlist);
                tasks.push(async move { (position, entry, download.await) });
            }

            if tasks.is_empty() {
                break;
            }

            if let Some((position, entry, result)) = tasks.next().await {
                completed += 1;
                let result = result.unwrap_or_else(|e| Err(Error::runtime("playlist download task", e)));
                self.report_playlist_entry(entry, &result, playlist, completed, &progress_callback);
                results.push((position, result));
            }
        }

        // Downloads finish in any order, callers expect the order of the playlist
        results.sort_unstable_by_key(|(position, _)| *position);
        let results: Vec<_> = results.into_iter().map(|(_, result)| result).collect();

        let successful = results.iter().filter(|r| r.is_ok()).count();
        let failed = results.len() - successful;
        let playlist_duration = playlist_start.elapsed();

        self.emit_event(crate::events::DownloadEvent::PlaylistCompleted {
            playlist_id: playlist.id.clone(),
            total_items: total_videos,
            successful,
            failed,
            duration: playlist_duration,
        });

        tracing::info!(
            successful = successful,
            total = playlist.entry_count(),
            playlist_id = playlist.id,
            "✅ Parallel playlist download completed"
        );

        Ok(results)
    }

    /// Reports that an entry cannot be downloaded, and returns its result.
    fn reject_unavailable_playlist_entry<F>(
        &self,
        entry: &PlaylistEntry,
        playlist: &Playlist,
        completed: usize,
        progress_callback: &Option<F>,
    ) -> crate::error::Result<PathBuf>
    where
        F: Fn(PlaylistDownloadProgress),
    {
        tracing::warn!(title = entry.title, id = entry.id, "Skipping unavailable video");

        let error = Error::video_fetch(&entry.url, format!("Video {} is not available", entry.id));
        let result = Err(error);
        self.report_playlist_entry(entry, &result, playlist, completed, progress_callback);
        result
    }

    /// Downloads an entry in the background. Dropping the handle stops the download.
    fn spawn_playlist_download_task(
        &self,
        entry: &PlaylistEntry,
        filename: String,
        playlist: &Playlist,
    ) -> AbortOnDropHandle<crate::error::Result<PathBuf>> {
        self.emit_event(crate::events::DownloadEvent::PlaylistItemStarted {
            playlist_id: playlist.id.clone(),
            index: entry.index.unwrap_or(0),
            total: playlist.entry_count(),
            video_id: entry.id.clone(),
        });

        let downloader = self.clone();
        let url = entry.url.clone();
        AbortOnDropHandle::new(tokio::spawn(async move {
            tracing::debug!(url = url, filename = filename, "📥 Downloading video from playlist");

            let video = downloader.fetch_video_infos(url).await?;
            downloader.download_video(&video, &filename).await
        }))
    }

    /// Announces the outcome of an entry with an event, and to the progress callback.
    fn report_playlist_entry<F>(
        &self,
        entry: &PlaylistEntry,
        result: &crate::error::Result<PathBuf>,
        playlist: &Playlist,
        completed: usize,
        progress_callback: &Option<F>,
    ) where
        F: Fn(PlaylistDownloadProgress),
    {
        let playlist_id = playlist.id.clone();
        let index = entry.index.unwrap_or(0);
        let total = playlist.entry_count();
        let video_id = entry.id.clone();

        self.emit_event(match result {
            Ok(path) => crate::events::DownloadEvent::PlaylistItemCompleted {
                playlist_id,
                index,
                total,
                video_id,
                output_path: path.clone(),
            },
            Err(e) => crate::events::DownloadEvent::PlaylistItemFailed {
                playlist_id,
                index,
                total,
                video_id,
                error: e.to_string(),
            },
        });

        if let Some(callback) = progress_callback {
            callback(PlaylistDownloadProgress {
                entry: entry.clone(),
                result: match result {
                    Ok(path) => Ok(path.clone()),
                    Err(e) => Err(e.to_string()),
                },
                completed,
                total,
            });
        }
    }

    /// Downloads specific videos from a playlist, like [`Self::download_playlist`].
    ///
    /// # Arguments
    ///
    /// * `playlist` - The `Playlist` metadata struct.
    /// * `indices` - A slice of indices (0-based) of videos to download. Unknown ones are ignored.
    /// * `output_pattern` - pattern for output filenames.
    ///
    /// # Returns
    ///
    /// The paths of the videos that could be downloaded, in the order of `indices`.
    ///
    /// # Errors
    ///
    /// Returns the first error if no video could be downloaded.
    pub async fn download_playlist_items(
        &self,
        playlist: &Playlist,
        indices: &[usize],
        output_pattern: impl AsRef<str>,
    ) -> crate::error::Result<Vec<PathBuf>> {
        let entries = indices
            .iter()
            .filter_map(|&index| {
                let mut entry = playlist.get_entry_by_index(index)?.clone();
                entry.index.get_or_insert(index + 1);
                Some(entry)
            })
            .collect();
        let selection = Playlist {
            entries,
            ..playlist.clone()
        };
        self.download_playlist(&selection, output_pattern).await
    }

    /// Downloads a range of videos from a playlist, like [`Self::download_playlist`].
    ///
    /// # Arguments
    ///
    /// * `playlist` - The `Playlist` metadata struct.
    /// * `start` - The start index (0-based, inclusive).
    /// * `end` - The end index (0-based, inclusive).
    /// * `output_pattern` - pattern for output filenames.
    ///
    /// # Returns
    ///
    /// The paths of the videos that could be downloaded, in the order of the playlist.
    ///
    /// # Errors
    ///
    /// Returns the first error if no video could be downloaded.
    pub async fn download_playlist_range(
        &self,
        playlist: &Playlist,
        start: usize,
        end: usize,
        output_pattern: impl AsRef<str>,
    ) -> crate::error::Result<Vec<PathBuf>> {
        let end = end.min(playlist.entry_count().saturating_sub(1));
        let indices: Vec<usize> = (start..=end).collect();
        self.download_playlist_items(playlist, &indices, output_pattern).await
    }
}
