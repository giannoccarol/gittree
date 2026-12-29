//! Texts for dates, hashes, paths and errors.

use gittree_core::{Error, git::network_error::strip_transport_noise};
use gittree_services::ai::Language;
use jiff::{Timestamp, tz::TimeZone};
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
    let (day, clock) = (time.strftime("%-d"), time.strftime("%Y, %H:%M"));
    format!("{day} {} {clock}", italian_month(time.month()))
}

fn italian_month(month: i8) -> &'static str {
    let months = [
        "gen", "feb", "mar", "apr", "mag", "giu", "lug", "ago", "set", "ott", "nov", "dic",
    ];
    months[usize::from(month.unsigned_abs()) - 1]
}

/// Day and month, where there is room for little else.
pub fn day(seconds: i64) -> String {
    day_in(seconds, TimeZone::system())
}

fn day_in(seconds: i64, zone: TimeZone) -> String {
    let Ok(timestamp) = Timestamp::from_second(seconds) else {
        return String::new();
    };
    let time = timestamp.to_zoned(zone);
    match i18n::language() {
        Language::English => time.strftime("%b %-d").to_string(),
        Language::Italian => format!("{} {}", time.strftime("%-d"), italian_month(time.month())),
    }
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
        assert_eq!(day_in(1_700_000_000, TimeZone::UTC), "Nov 14");
        assert_eq!(split_remote("origin/feature/a"), ("origin", "feature/a"));
        assert_eq!(file_name("src/a/"), "a");
        assert_eq!(short_hash("abc"), "abc");
    }
}
