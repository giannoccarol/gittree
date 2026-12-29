//! English and Italian texts.

use gpui::{App, Global, SharedString};
use serde_json::Value;
use std::collections::HashMap;
use std::fmt::Display;
use std::sync::LazyLock;
use std::sync::atomic::{AtomicBool, Ordering};

use gittree_services::ai::Language;

type Texts = HashMap<String, SharedString>;

static ENGLISH: LazyLock<Texts> = LazyLock::new(|| load(include_str!("../assets/locales/en.json")));
static ITALIAN: LazyLock<Texts> = LazyLock::new(|| load(include_str!("../assets/locales/it.json")));
static ITALIAN_ACTIVE: AtomicBool = AtomicBool::new(false);

/// `{"tabs": {"add": "…"}}` becomes `tabs.add`.
fn load(json: &str) -> Texts {
    fn walk(prefix: &str, value: Value, texts: &mut Texts) {
        match value {
            Value::Object(entries) => {
                for (key, value) in entries {
                    let dot = if prefix.is_empty() { "" } else { "." };
                    walk(&format!("{prefix}{dot}{key}"), value, texts);
                }
            }
            Value::String(text) => drop(texts.insert(prefix.to_owned(), text.into())),
            _ => {}
        }
    }
    let mut texts = Texts::new();
    walk(
        "",
        serde_json::from_str(json).unwrap_or_default(),
        &mut texts,
    );
    texts
}

pub fn language() -> Language {
    match ITALIAN_ACTIVE.load(Ordering::Relaxed) {
        true => Language::Italian,
        false => Language::English,
    }
}

/// Tells the views when the language changes. They read the texts again at each
/// drawing, so it is only for what keeps one.
pub struct ActiveLanguage;

impl Global for ActiveLanguage {}

pub fn set_language(language: Language, cx: &mut App) {
    let italian = language == Language::Italian;
    ITALIAN_ACTIVE.store(italian, Ordering::Relaxed);
    gpui_component::set_locale(if italian { "it" } else { "en" });
    cx.set_global(ActiveLanguage);
    cx.refresh_windows();
}

/// Language of the system.
pub fn system_language() -> Language {
    let locale = sys_locale::get_locale().unwrap_or_default().to_lowercase();
    if locale.starts_with("it") {
        Language::Italian
    } else {
        Language::English
    }
}

/// Text in the active language. An unknown key is shown as it is.
pub fn t(key: &str) -> SharedString {
    lookup(key).unwrap_or_else(|| key.to_owned().into())
}

fn lookup(key: &str) -> Option<SharedString> {
    let active = if language() == Language::Italian {
        &ITALIAN
    } else {
        &ENGLISH
    };
    active.get(key).or_else(|| ENGLISH.get(key)).cloned()
}

/// Replaces `{{name}}` in a text. With a `count`, the singular or the plural
/// is chosen where the text has both. Use it through `tr!`.
pub fn format(key: &str, values: &[(&str, &dyn Display)]) -> SharedString {
    let count = values
        .iter()
        .find(|(name, _)| *name == "count")
        .map(|(_, count)| count.to_string());
    let plural = count.and_then(|count| {
        lookup(&format!(
            "{key}_{}",
            if count == "1" { "one" } else { "other" }
        ))
    });
    let mut text = plural.unwrap_or_else(|| t(key)).to_string();
    for (name, value) in values {
        text = text.replace(&format!("{{{{{name}}}}}"), &value.to_string());
    }
    text.into()
}

/// `tr!("details.files", count = 3)`
#[macro_export]
macro_rules! tr {
    ($key:expr, $($name:ident = $value:expr),+ $(,)?) => {
        $crate::i18n::format($key, &[$((stringify!($name), &$value as &dyn std::fmt::Display)),+])
    };
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    fn placeholders(text: &str) -> BTreeSet<&str> {
        let parts = text.split("{{").skip(1);
        parts
            .filter_map(|part| part.split_once("}}"))
            .map(|(name, _)| name)
            .collect()
    }

    #[test]
    fn both_languages_have_the_same_texts() {
        let keys =
            |texts: &'static Texts| texts.keys().map(String::as_str).collect::<BTreeSet<_>>();
        let (english, italian) = (keys(&ENGLISH), keys(&ITALIAN));
        let different: Vec<_> = english.symmetric_difference(&italian).collect();
        assert!(different.is_empty(), "{different:?}");
        for (key, text) in &*ENGLISH {
            assert_eq!(placeholders(text), placeholders(&ITALIAN[key]), "{key}");
        }
    }

    #[test]
    fn every_key_in_the_sources_exists() {
        // Every text that starts with the name of a section is a key.
        let sections: BTreeSet<_> = ENGLISH
            .keys()
            .filter_map(|key| key.split('.').next())
            .collect();
        let pattern = regex::Regex::new(r#""([a-zA-Z]+)\.([a-zA-Z_.]+)""#).unwrap();
        let mut found = 0;
        crate::for_each_source(|path, text| {
            for capture in pattern
                .captures_iter(text)
                .filter(|it| sections.contains(&it[1]))
            {
                let key = format!("{}.{}", &capture[1], &capture[2]);
                let known =
                    ENGLISH.contains_key(&key) || ENGLISH.contains_key(&format!("{key}_one"));
                assert!(known, "{path}: {key}");
                found += 1;
            }
        });
        assert!(found > 300, "{found}");
    }

    #[test]
    fn plurals_and_values() {
        assert_eq!(tr!("details.files", count = 1), "1 file");
        assert_eq!(tr!("details.files", count = 3), "3 files");
        assert_eq!(tr!("statusBar.onBranch", branch = "main"), "On main");
        assert_eq!(t("no.such.key"), "no.such.key");
    }
}
