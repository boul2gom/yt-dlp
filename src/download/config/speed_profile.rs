//! Speed profiles for download optimization.
//!
//! This module provides different speed profiles that automatically configure
//! download parameters based on the user's bandwidth and use case.

use std::fmt;

/// Default concurrent downloads for Conservative profile
const CONSERVATIVE_CONCURRENT: usize = 3;
/// Default concurrent downloads for Balanced profile
const BALANCED_CONCURRENT: usize = 4;
/// Default concurrent downloads for Aggressive profile
const AGGRESSIVE_CONCURRENT: usize = 6;

/// Default segment size for Conservative profile (5 MB)
const CONSERVATIVE_SEGMENT_SIZE: usize = 5 * 1024 * 1024;
/// Default segment size for Balanced profile (8 MB)
const BALANCED_SEGMENT_SIZE: usize = 8 * 1024 * 1024;
/// Default segment size for Aggressive profile (10 MB)
const AGGRESSIVE_SEGMENT_SIZE: usize = 10 * 1024 * 1024;

/// Default parallel segments for Conservative profile
const CONSERVATIVE_PARALLEL: usize = 4;
/// Default parallel segments for Balanced profile
const BALANCED_PARALLEL: usize = 5;
/// Default parallel segments for Aggressive profile
const AGGRESSIVE_PARALLEL: usize = 6;

/// Download speed profile
///
/// Different profiles optimize download parameters for various network conditions
/// and use cases. Each profile adjusts concurrent downloads, parallel segments
/// and segment size to match the expected bandwidth.
#[derive(Debug, Clone, Copy, Hash, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum SpeedProfile {
    /// Conservative profile for slower connections (< 50 Mbps)
    ///
    /// Best for:
    /// - Standard internet connections
    /// - Avoiding network congestion
    /// - Limited bandwidth scenarios
    Conservative,

    /// Balanced profile for medium-speed connections (50-500 Mbps)
    ///
    /// Best for:
    /// - Most modern internet connections
    /// - General use cases
    /// - Balance between speed and resource usage
    #[default]
    Balanced,

    /// Aggressive profile for high-speed connections (> 500 Mbps)
    ///
    /// Best for:
    /// - High-bandwidth connections (fiber, gigabit)
    /// - Maximizing download speed
    /// - Systems with ample resources
    Aggressive,
}

impl SpeedProfile {
    /// Get the maximum number of concurrent downloads for this profile
    ///
    /// # Returns
    ///
    /// Maximum number of concurrent downloads
    pub fn max_concurrent_downloads(&self) -> usize {
        match self {
            Self::Conservative => CONSERVATIVE_CONCURRENT,
            Self::Balanced => BALANCED_CONCURRENT,
            Self::Aggressive => AGGRESSIVE_CONCURRENT,
        }
    }

    /// Get the segment size in bytes for this profile
    ///
    /// # Returns
    ///
    /// Segment size in bytes
    pub fn segment_size(&self) -> usize {
        match self {
            Self::Conservative => CONSERVATIVE_SEGMENT_SIZE,
            Self::Balanced => BALANCED_SEGMENT_SIZE,
            Self::Aggressive => AGGRESSIVE_SEGMENT_SIZE,
        }
    }

    /// Get the number of parallel segments per download for this profile
    ///
    /// # Returns
    ///
    /// Number of parallel segments
    pub fn parallel_segments(&self) -> usize {
        match self {
            Self::Conservative => CONSERVATIVE_PARALLEL,
            Self::Balanced => BALANCED_PARALLEL,
            Self::Aggressive => AGGRESSIVE_PARALLEL,
        }
    }

    /// Get the maximum number of concurrent downloads for playlists
    ///
    /// This limits how many videos can be downloaded simultaneously in a playlist
    pub fn max_playlist_concurrent_downloads(&self) -> usize {
        match self {
            Self::Conservative => 2,
            Self::Balanced => 3,
            Self::Aggressive => 5,
        }
    }
}

impl fmt::Display for SpeedProfile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Conservative => write!(f, "Conservative"),
            Self::Balanced => write!(f, "Balanced"),
            Self::Aggressive => write!(f, "Aggressive"),
        }
    }
}
