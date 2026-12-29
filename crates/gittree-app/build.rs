//! What the linker adds to the program on each system.

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("linux") {
        // Packages carry in `lib` what some distributions do not install. The
        // old kind of path also serves the libraries that those need.
        println!("cargo::rustc-link-arg-bins=-Wl,--disable-new-dtags,-rpath,$ORIGIN/lib");
    }
    #[cfg(windows)]
    windows_resources();
}

/// The icon and the version that Windows shows for the file.
#[cfg(windows)]
fn windows_resources() {
    println!("cargo::rerun-if-changed=../../packaging/windows.rc");
    println!("cargo::rerun-if-changed=../../packaging/icon.ico");
    println!("cargo::rerun-if-changed=../../package.json");
    let text = std::fs::read_to_string("../../package.json").expect("package.json is missing");
    let manifest: serde_json::Value =
        serde_json::from_str(&text).expect("package.json is not valid");
    let version = manifest["version"]
        .as_str()
        .expect("package.json has no version");
    let numbers = version
        .split('-')
        .next()
        .unwrap_or_default()
        .replace('.', ",");
    let macros = [
        format!("GITTREE_VERSION_NUMBERS={numbers},0"),
        format!("GITTREE_VERSION=\"{version}\""),
    ];
    embed_resource::compile("../../packaging/windows.rc", macros)
        .manifest_required()
        .unwrap();
}
