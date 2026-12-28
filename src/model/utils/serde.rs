//! Serde utilities for serializing and deserializing data.

use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

/// Fix issue with 'none' string in JSON.
pub fn json_none<'de, D>(deserializer: D) -> Result<Option<String>, D::Error>
where
    D: Deserializer<'de>,
{
    let string: Option<String> = Option::deserialize(deserializer)?;

    match string.as_deref() {
        Some("none") => Ok(None),
        _ => Ok(string),
    }
}

/// Reads an optional value without ever failing: a value of an unexpected type counts as absent.
///
/// Each site fills the fields its own way, and one odd detail must not make the whole video unusable.
/// An integer sent as a float (e.g. `1700000000.0`) and a text sent as a number are converted.
pub(crate) fn json_lenient<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: DeserializeOwned + Default,
{
    let value = Value::deserialize(deserializer)?;
    if value.is_null() {
        return Ok(T::default());
    }

    let error = match T::deserialize(&value) {
        Ok(value) => return Ok(value),
        Err(error) => error,
    };
    if let Value::Number(number) = &value {
        let integer = number.as_f64().map(|float| Value::from(float as i64));
        let text = Value::from(number.to_string());
        let mut conversions = integer.into_iter().chain([text]);
        if let Some(value) = conversions.find_map(|value| T::deserialize(value).ok()) {
            return Ok(value);
        }
    }
    tracing::warn!(error = %error, "Ignoring malformed value in yt-dlp output");
    Ok(T::default())
}

/// Logs the list items skipped because they do not have the expected shape.
///
/// One malformed format or thumbnail must not make the whole video unusable.
pub(crate) struct LogSkipped;

impl serde_with::InspectError for LogSkipped {
    fn inspect_error(error: impl serde::de::Error) {
        tracing::warn!(error = %error, "Skipping malformed item in yt-dlp output");
    }
}

/// Serializes a value to a JSON string, returning an empty string on failure.
///
/// # Arguments
///
/// * `value` - The value to serialize
///
/// # Returns
///
/// The JSON string representation, or an empty string if serialization fails.
pub fn serialize_json<T: Serialize>(value: &T) -> String {
    serde_json::to_string(value).unwrap_or_default()
}

/// Serializes an optional value to an optional JSON string, returning `None` if the input is `None`.
///
/// # Arguments
///
/// * `value` - The optional value to serialize
///
/// # Returns
///
/// `Some(json_string)` if the value is `Some`, `None` otherwise.
/// On serialization failure, returns `Some("")`.
pub fn serialize_json_opt<T: Serialize>(value: Option<T>) -> Option<String> {
    value.map(|v| serde_json::to_string(&v).unwrap_or_default())
}
