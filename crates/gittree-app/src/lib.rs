//! GitTree: the native interface over `gittree-services`.

pub mod ahead;
pub mod app;
pub mod assets;
pub mod diff;
pub mod format;
pub mod frame;
pub mod graph_layout;
pub mod i18n;
pub mod naming;
pub mod preferences;
pub mod services;
pub mod session;
pub mod theme;
pub mod ui;
pub mod views;
pub mod work;

/// Calls `visit` with every source file of the application.
#[cfg(test)]
fn for_each_source(mut visit: impl FnMut(&str, &str)) {
    let mut folders = vec![std::path::PathBuf::from(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/src"
    ))];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
            } else {
                visit(
                    &path.display().to_string(),
                    &std::fs::read_to_string(&path).unwrap(),
                );
            }
        }
    }
}
