//! Draws the real window without a display, on a real repository.
//!
//! With `GITTREE_SCREENSHOTS=<folder>` every screen is also written there.
//! The arguments choose the screens, as for the other tests. The screens run
//! one after the other on the first thread, the only one macOS draws from.

#[cfg(unix)]
mod fixture;
#[cfg(unix)]
mod github;
#[cfg(unix)]
mod reference;
#[cfg(unix)]
mod screens;

#[cfg(unix)]
fn main() {
    let wanted: Vec<String> = std::env::args()
        .skip(1)
        .filter(|argument| !argument.starts_with('-'))
        .collect();
    let chosen =
        |name: &str| wanted.is_empty() || wanted.iter().any(|part| name.contains(part.as_str()));
    let mut failed = Vec::new();
    for (name, screen) in screens::ALL
        .into_iter()
        .chain(reference::ALL)
        .filter(|(name, _)| chosen(name))
    {
        let passed = std::panic::catch_unwind(screen).is_ok();
        println!("screen {name} ... {}", if passed { "ok" } else { "FAILED" });
        if !passed {
            failed.push(name);
        }
    }
    assert!(failed.is_empty(), "failed screens: {}", failed.join(", "));
}

/// GPUI cannot draw without a display on Windows.
#[cfg(not(unix))]
fn main() {}
