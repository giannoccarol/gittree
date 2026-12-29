//! Reads the version from `package.json`, where semantic-release writes it.

use std::fs;

const MANIFEST: &str = "../../package.json";

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-changed={MANIFEST}");
    let text = fs::read_to_string(MANIFEST).expect("package.json is missing");
    let manifest: serde_json::Value =
        serde_json::from_str(&text).expect("package.json is not valid");
    let version = manifest["version"]
        .as_str()
        .expect("package.json has no version");
    println!("cargo::rustc-env=GITTREE_VERSION={version}");
}
