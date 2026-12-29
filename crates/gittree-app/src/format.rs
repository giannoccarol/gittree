//! Texts for dates, hashes, paths and errors.

use gittree_core::{Error, git::network_error::strip_transport_noise};
use gittree_services::ai::Language;
use jiff::{Timestamp, Zoned, tz::TimeZone};
use std::path::Path;

use crate::{i18n, tr};

/// Short date and time in the zone of the computer.
pub fn date_time(seconds: i64) -> String {
    in_zone(seconds, TimeZone::system(), true)
}

/// With the name of the month, where there is room for it.
pub fn long_date_time(seconds: i64) -> String {
    long(seconds, TimeZone::system())
}

fn long(seconds: i64, zone: TimeZone) -> String {
    let Ok(timestamp) = Timestamp::from_second(seconds) else {
        return String::new();
    };
    let time = timestamp.to_zoned(zone);
    if i18n::language() == Language::English {
        return time.strftime("%b %-d, %Y, %-I:%M %p").to_string();
    }
    format!("{} {}", italian_day(&time), time.strftime("%Y, %H:%M"))
}

fn italian_day(time: &Zoned) -> String {
    let months = [
        "gen", "feb", "mar", "apr", "mag", "giu", "lug", "ago", "set", "ott", "nov", "dic",
    ];
    let month = months[usize::from(time.month().unsigned_abs()) - 1];
    format!("{} {month}", time.day())
}

/// Only the day and the month.
pub fn day(seconds: i64) -> String {
    let Ok(timestamp) = Timestamp::from_second(seconds) else {
        return String::new();
    };
    let time = timestamp.to_zoned(TimeZone::system());
    match i18n::language() {
        Language::English => time.strftime("%b %-d").to_string(),
        Language::Italian => italian_day(&time),
    }
}

/// Down to the second.
pub fn exact_time(seconds: i64) -> String {
    let Ok(timestamp) = Timestamp::from_second(seconds) else {
        return String::new();
    };
    let format = match i18n::language() {
        Language::English => "%-m/%-d/%Y, %-I:%M:%S %p",
        Language::Italian => "%-d/%-m/%Y, %H:%M:%S",
    };
    let time = timestamp.to_zoned(TimeZone::system());
    time.strftime(format).to_string()
}

pub fn date(seconds: i64) -> String {
    in_zone(seconds, TimeZone::system(), false)
}

/// For the times of the hosting services.
pub fn iso_date_time(text: &str) -> String {
    text.parse::<Timestamp>()
        .map_or_else(|_| text.to_owned(), |time| date_time(time.as_second()))
}

fn in_zone(seconds: i64, zone: TimeZone, time: bool) -> String {
    let Ok(timestamp) = Timestamp::from_second(seconds) else {
        return String::new();
    };
    let format = match (i18n::language(), time) {
        (Language::Italian, true) => "%d/%m/%y, %H:%M",
        (Language::Italian, false) => "%d/%m/%y",
        (Language::English, true) => "%-m/%-d/%y, %-I:%M %p",
        (Language::English, false) => "%-m/%-d/%y",
    };
    timestamp.to_zoned(zone).strftime(format).to_string()
}

pub fn short_hash(hash: &str) -> &str {
    hash.get(..7).unwrap_or(hash)
}

/// A little longer, over the dialogs about one commit.
pub fn title_hash(hash: &str) -> &str {
    hash.get(..8).unwrap_or(hash)
}

pub fn file_name(path: &str) -> &str {
    path.trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or(path)
}

pub fn folder_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

/// `origin/feature/a` is the branch `feature/a` of `origin`.
pub fn split_remote(name: &str) -> (&str, &str) {
    name.split_once('/').unwrap_or(("", name))
}

/// The message of an error in the active language, where there is one.
pub fn error_text(error: &Error) -> String {
    match error.root() {
        Error::NetworkTimeout { command, seconds } => tr!(
            "errors.networkTimeout",
            command = command,
            seconds = seconds
        )
        .to_string(),
        _ => strip_transport_noise(&error.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_and_names() {
        assert_eq!(
            in_zone(1_700_000_000, TimeZone::UTC, true),
            "11/14/23, 10:13 PM"
        );
        assert_eq!(long(1_700_000_000, TimeZone::UTC), "Nov 14, 2023, 10:13 PM");
        assert_eq!(split_remote("origin/feature/a"), ("origin", "feature/a"));
        assert_eq!(file_name("src/a/"), "a");
        assert_eq!(short_hash("abc"), "abc");
    }
}
