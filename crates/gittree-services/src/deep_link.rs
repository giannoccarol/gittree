//! `gittree://open?path=/absolute/path`

use std::path::PathBuf;
use url::Url;

/// The folder a link asks to open. The caller still has to check that it is a
/// repository, because any web page can produce such a link.
pub fn parse_deep_link(link: &str) -> Option<PathBuf> {
    let url = Url::parse(link).ok()?;
    if url.scheme() != "gittree" || url.host_str() != Some("open") {
        return None;
    }
    let (_, path) = url.query_pairs().find(|(name, _)| name == "path")?;
    let bytes = path.as_bytes();
    let drive = bytes.len() > 2
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'\\' | b'/');
    let valid = (path.starts_with('/') || drive)
        && path.len() <= 4096
        && !path.contains(['\0', '\r', '\n']);
    valid.then(|| PathBuf::from(path.as_ref()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_absolute_paths_only() {
        let parse = |link| parse_deep_link(link).map(|path| path.to_string_lossy().into_owned());
        assert_eq!(
            parse("gittree://open?path=/home/me/my%20app").as_deref(),
            Some("/home/me/my app")
        );
        assert_eq!(
            parse("gittree://open?path=C%3A%5Cwork").as_deref(),
            Some("C:\\work")
        );
        for bad in [
            "gittree://open",
            "gittree://open?path=",
            "gittree://open?path=relative",
            "gittree://other?path=/a",
            "https://open?path=/a",
            "gittree://open?path=/a%0Ab",
            "nothing",
        ] {
            assert_eq!(parse(bad), None, "{bad}");
        }
    }
}
