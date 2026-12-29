//! Icons and fonts inside the program.

use gpui::{App, AssetSource, Result, SharedString};
use gpui_component::Icon;
use rust_embed::RustEmbed;
use std::borrow::Cow;

#[derive(RustEmbed)]
#[folder = "assets"]
#[include = "icons/*.svg"]
#[include = "fonts/*.ttf"]
#[include = "icon.png"]
struct Files;

pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        let path = library_icon(path).unwrap_or(path);
        Ok(Files::get(path).map(|file| file.data))
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let names = Files::iter().filter(|name| name.starts_with(path));
        Ok(names
            .map(|name| SharedString::from(name.into_owned()))
            .collect())
    }
}

/// The component library asks for its own icon set by name. Everything is
/// drawn with Phosphor instead, so that one family is used everywhere.
fn library_icon(path: &str) -> Option<&'static str> {
    let name = path.strip_prefix("icons/")?.strip_suffix(".svg")?;
    Some(match name {
        "check" | "circle-check" | "chevron-down" | "chevron-up" | "chevron-left"
        | "chevron-right" | "chevrons-up-down" | "close" | "search" | "loader"
        | "loader-circle" | "circle-x" | "triangle-alert" | "ellipsis" | "eye-off"
        | "refresh-cw" | "external-link" | "delete" | "inbox" | "ban" => match name {
            "circle-check" => "icons/check-circle.svg",
            "chevron-down" => "icons/caret-down.svg",
            "chevron-up" => "icons/caret-up.svg",
            "chevron-left" => "icons/caret-left.svg",
            "chevron-right" => "icons/caret-right.svg",
            "chevrons-up-down" => "icons/caret-up-down.svg",
            "close" => "icons/x.svg",
            "search" => "icons/magnifying-glass.svg",
            "loader" | "loader-circle" => "icons/circle-notch.svg",
            "circle-x" => "icons/x-circle.svg",
            "triangle-alert" => "icons/warning.svg",
            "ellipsis" => "icons/dots-three.svg",
            "eye-off" => "icons/eye-slash.svg",
            "refresh-cw" => "icons/arrows-clockwise.svg",
            "external-link" => "icons/arrow-square-out.svg",
            "delete" => "icons/trash.svg",
            "inbox" => "icons/tray.svg",
            "ban" => "icons/prohibit.svg",
            _ => return None,
        },
        _ => return None,
    })
}

/// A Phosphor icon by name.
pub fn icon(name: &'static str) -> Icon {
    Icon::empty().path(SharedString::from(format!("icons/{name}.svg")))
}

pub fn load_fonts(cx: &App) {
    let fonts = Files::iter().filter(|name| name.starts_with("fonts/"));
    let fonts = fonts
        .filter_map(|name| Files::get(&name))
        .map(|file| file.data)
        .collect();
    if let Err(error) = cx.text_system().add_fonts(fonts) {
        log::warn!("Could not load the fonts: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_icon_in_the_sources_exists() {
        // Also the names given to the helpers that draw an icon.
        let pattern = regex::Regex::new(concat!(
            r#"\b(?:icon|menu_item|danger_item|empty_state|show_message)\(\s*"([a-z0-9-]+)""#,
            r#"|\b(?:icon_button|round|toggle)\(\s*[^,]+,\s*"([a-z0-9-]+)""#,
            r#"|\bnotice\(\s*Tone::\w+,\s*"([a-z0-9-]+)"|"icons/([a-z0-9-]+)\.svg""#,
        ));
        let pattern = pattern.unwrap();
        let mut found = 0;
        crate::for_each_source(|path, text| {
            for capture in pattern.captures_iter(text) {
                let name = capture.iter().skip(1).flatten().next().unwrap().as_str();
                assert!(
                    Files::get(&format!("icons/{name}.svg")).is_some(),
                    "{path}: {name}"
                );
                found += 1;
            }
        });
        assert!(found > 15);
    }
}
