//! Subtitle format conversion utilities.
//!
//! This module provides functionality to convert between different subtitle formats,
//! primarily VTT (WebVTT) and SRT (SubRip).

use std::path::Path;
use std::sync::LazyLock;

use regex::{Captures, Regex};
use tokio::fs;

use super::subtitle_validator::VTT_TIMESTAMP_RE;
use crate::error::{Error, Result};
use crate::model::caption::Extension;

/// Convert a subtitle file from one format to another.
///
/// # Arguments
///
/// * `input_path` - Path to the input subtitle file
/// * `output_path` - Path to the output subtitle file
/// * `target_format` - Target format for conversion
///
/// # Errors
///
/// Returns an error if the file cannot be read, the format is unsupported, or conversion fails
///
/// # Supported Conversions
///
/// - VTT to SRT
/// - SRT to VTT
pub async fn convert_subtitle(
    input_path: impl AsRef<Path>,
    output_path: impl AsRef<Path>,
    target_format: Extension,
) -> Result<()> {
    let input_path = input_path.as_ref();
    let output_path = output_path.as_ref();

    tracing::debug!(
        input = ?input_path,
        output = ?output_path,
        target_format = ?target_format,
        "💬 Converting subtitle"
    );

    // Read input file
    let content = super::read_subtitle(input_path).await?;

    // Detect source format
    let source_format = super::detect_subtitle_format(&content)?;

    tracing::debug!(format = ?source_format, "💬 Detected source subtitle format");

    // Convert based on source and target formats
    let converted_content = match (source_format, target_format) {
        (Extension::Vtt, Extension::Srt) => vtt_to_srt(&content),
        (Extension::Srt, Extension::Vtt) => srt_to_vtt(&content)?,
        (source, target) if source == target => {
            tracing::debug!("💬 Source and target formats are the same, copying file");
            content
        }
        (source, target) => {
            return Err(Error::FormatIncompatible {
                format_id: format!("{source:?}"),
                reason: format!("Unsupported subtitle conversion to {target:?}"),
            });
        }
    };

    // Write output file
    fs::write(output_path, converted_content).await?;

    tracing::info!(path = ?output_path, "✅ Successfully converted subtitle");

    Ok(())
}

/// Convert VTT (WebVTT) format to SRT (SubRip) format.
///
/// Position settings have no equivalent in SRT and are dropped, like comments and styles.
fn vtt_to_srt(vtt_content: &str) -> String {
    let lines: Vec<&str> = vtt_content.lines().map(str::trim).collect();
    let mut srt = String::new();
    let mut index = 1;

    for block in lines.split(|line| line.is_empty()) {
        // The time range comes first, or after the cue identifier. Other blocks are not cues
        let Some(position) = block.iter().take(2).position(|line| line.contains("-->")) else {
            continue;
        };
        let Some(time_range) = vtt_to_srt_time_range(block[position]) else {
            continue;
        };
        let text: Vec<String> = block[position + 1..]
            .iter()
            .map(|line| to_plain_text(line))
            .filter(|line| !line.trim().is_empty())
            .collect();
        if !text.is_empty() {
            srt.push_str(&format!("{index}\n{time_range}\n{}\n\n", text.join("\n")));
            index += 1;
        }
    }
    srt
}

/// Processes an SRT timestamp line and the subtitle text lines that follow it.
///
/// Converts the timestamp from SRT format (`HH:MM:SS,mmm`) to VTT format
/// (`HH:MM:SS.mmm`), then appends all subsequent text lines until an empty line
/// is encountered.  Advances `i` past all consumed lines.
///
/// # Arguments
///
/// * `lines` - All SRT lines as a slice.
/// * `i` - Current line index (pointing at the timestamp line); updated in-place.
/// * `vtt_output` - The VTT output buffer being built.
fn process_srt_timestamp_block(lines: &[&str], i: &mut usize, vtt_output: &mut String) {
    let converted_timestamp = lines[*i].trim().replace(',', ".");
    vtt_output.push_str(&format!("{}\n", converted_timestamp));
    *i += 1;

    while *i < lines.len() {
        let text_line = lines[*i].trim();
        if text_line.is_empty() {
            vtt_output.push('\n');
            break;
        }
        vtt_output.push_str(&format!("{}\n", text_line));
        *i += 1;
    }
}

/// Convert SRT (SubRip) format to VTT (WebVTT) format.
///
/// # Arguments
///
/// * `srt_content` - The SRT subtitle content
///
/// # Errors
///
/// Returns an error if the conversion fails
fn srt_to_vtt(srt_content: &str) -> Result<String> {
    let mut vtt_output = String::from("WEBVTT\n\n");
    let lines: Vec<&str> = srt_content.lines().collect();
    let mut i = 0;

    while i < lines.len() {
        let line = lines[i].trim();

        // Skip subtitle index numbers
        if line.chars().all(|c| c.is_ascii_digit()) {
            i += 1;
            continue;
        }

        // Check if this is a timestamp line
        if line.contains(" --> ") {
            process_srt_timestamp_block(&lines, &mut i, &mut vtt_output);
        }

        i += 1;
    }

    Ok(vtt_output)
}

/// Removes the tags that SRT does not know, and decodes the escaped characters.
fn to_plain_text(text: &str) -> String {
    static TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<(/?)([^>\s.]*)[^>]*>").expect("valid tag regex"));

    TAG.replace_all(text, |tag: &Captures| match &tag[2] {
        name @ ("b" | "i" | "u") => format!("<{}{name}>", &tag[1]),
        _ => String::new(),
    })
    .replace("&nbsp;", " ")
    .replace("&lrm;", "")
    .replace("&rlm;", "")
    .replace("&lt;", "<")
    .replace("&gt;", ">")
    .replace("&amp;", "&")
}

/// Converts the time range of a VTT cue, whose hours are optional.
fn vtt_to_srt_time_range(line: &str) -> Option<String> {
    let caps = VTT_TIMESTAMP_RE.captures(line)?;
    let time = |offset: usize| {
        let hours = caps.get(offset).map_or("00", |hours| hours.as_str());
        let (minutes, seconds, millis) = (&caps[offset + 1], &caps[offset + 2], &caps[offset + 3]);
        format!("{hours}:{minutes}:{seconds},{millis}")
    };
    Some(format!("{} --> {}", time(1), time(5)))
}
