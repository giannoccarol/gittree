//! Conflict markers inside a file and the snapshot that guards a resolution.

use sha2::{Digest, Sha256};

pub const MAX_CONFLICT_RESULT_BYTES: usize = 50 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConflictBlock {
    pub id: String,
    /// First and last line of the block, markers included, counted from 1.
    pub start_line: usize,
    pub end_line: usize,
    /// Common ancestor, present only with the diff3 and zdiff3 styles.
    pub base: Option<String>,
    pub current: String,
    pub incoming: String,
    /// The result when only one side really changed.
    pub smart_combination: Option<String>,
    /// Byte range of the block in the file.
    pub start_offset: usize,
    pub end_offset: usize,
}

pub fn parse_conflict_blocks(content: &str) -> Vec<ConflictBlock> {
    let lines = split_lines(content);
    let mut offsets = Vec::with_capacity(lines.len());
    let mut offset = 0;
    for line in &lines {
        offsets.push(offset);
        offset += line.len();
    }

    let mut blocks = Vec::new();
    let mut start = 0;
    while start < lines.len() {
        let found = is_marker(lines[start], b'<')
            .then(|| find_block(&lines, start))
            .flatten();
        let Some((base_marker, separator, end)) = found else {
            start += 1;
            continue;
        };
        let current = lines[start + 1..base_marker.unwrap_or(separator)].concat();
        let base = base_marker.map(|marker| lines[marker + 1..separator].concat());
        let incoming = lines[separator + 1..end].concat();
        let start_offset = offsets[start];
        blocks.push(ConflictBlock {
            id: digest([
                start_offset.to_string().as_bytes(),
                current.as_bytes(),
                incoming.as_bytes(),
            ]),
            start_line: start + 1,
            end_line: end + 1,
            smart_combination: safe_combination(base.as_deref(), &current, &incoming),
            base,
            current,
            incoming,
            start_offset,
            end_offset: offsets[end] + lines[end].len(),
        });
        start = end + 1;
    }
    blocks
}

pub fn has_unresolved_markers(content: &str) -> bool {
    split_lines(content)
        .iter()
        .any(|line| is_marker(line, b'<') || is_marker(line, b'>'))
}

/// Identifies the exact versions a resolution was based on.
pub fn conflict_snapshot<'a>(versions: impl IntoIterator<Item = &'a [u8]>) -> String {
    digest(versions)
}

/// Joins both sides when it cannot lose a change.
pub fn safe_combination(base: Option<&str>, current: &str, incoming: &str) -> Option<String> {
    if current == incoming || base == Some(incoming) {
        Some(current.to_owned())
    } else if base == Some(current) {
        Some(incoming.to_owned())
    } else {
        None
    }
}

/// Positions of the base marker, the separator and the end marker.
fn find_block(lines: &[&str], start: usize) -> Option<(Option<usize>, usize, usize)> {
    let mut base = None;
    let mut separator = None;
    for (index, line) in lines.iter().enumerate().skip(start + 1) {
        match separator {
            None if base.is_none() && is_marker(line, b'|') => base = Some(index),
            None if line.trim_end_matches(['\r', '\n']) == "=======" => separator = Some(index),
            Some(separator) if is_marker(line, b'>') => return Some((base, separator, index)),
            _ => {}
        }
    }
    None
}

fn is_marker(line: &str, symbol: u8) -> bool {
    let bytes = line.as_bytes();
    bytes.len() >= 7
        && bytes[..7].iter().all(|byte| *byte == symbol)
        && bytes.get(7).is_none_or(u8::is_ascii_whitespace)
}

/// Lines with their endings: `\n`, `\r\n` and a lone `\r`.
fn split_lines(content: &str) -> Vec<&str> {
    let bytes = content.as_bytes();
    let mut lines = Vec::new();
    let mut start = 0;
    for (index, byte) in bytes.iter().enumerate() {
        if *byte == b'\n' || (*byte == b'\r' && bytes.get(index + 1) != Some(&b'\n')) {
            lines.push(&content[start..=index]);
            start = index + 1;
        }
    }
    if start < content.len() {
        lines.push(&content[start..]);
    }
    lines
}

/// Length-prefixed, so moving bytes between parts changes the result.
fn digest<'a>(parts: impl IntoIterator<Item = &'a [u8]>) -> String {
    let mut hash = Sha256::new();
    for part in parts {
        hash.update(part.len().to_string());
        hash.update([0]);
        hash.update(part);
        hash.update([0]);
    }
    format!("{:x}", hash.finalize())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_two_way_blocks_with_offsets() {
        let content = "a\n<<<<<<< HEAD\nours\n=======\ntheirs\n>>>>>>> topic\nb\n";
        let blocks = parse_conflict_blocks(content);
        assert_eq!(blocks.len(), 1);
        let block = &blocks[0];
        assert_eq!((block.start_line, block.end_line), (2, 6));
        assert_eq!(
            (block.current.as_str(), block.incoming.as_str()),
            ("ours\n", "theirs\n")
        );
        assert_eq!((&block.base, &block.smart_combination), (&None, &None));
        assert_eq!(&content[..block.start_offset], "a\n");
        assert_eq!(&content[block.end_offset..], "b\n");
    }

    #[test]
    fn reads_diff3_blocks_and_combines_one_sided_changes() {
        let content = "<<<<<<< HEAD\nsame\n||||||| base\nsame\n=======\nnew\n>>>>>>> topic\n";
        let block = &parse_conflict_blocks(content)[0];
        assert_eq!(block.base.as_deref(), Some("same\n"));
        assert_eq!(block.smart_combination.as_deref(), Some("new\n"));
    }

    #[test]
    fn keeps_crlf_and_multibyte_text() {
        let content = "è\r\n<<<<<<< HEAD\r\nà\r\n=======\r\nù\r\n>>>>>>> x\r\n";
        let block = &parse_conflict_blocks(content)[0];
        assert_eq!(
            (block.current.as_str(), block.incoming.as_str()),
            ("à\r\n", "ù\r\n")
        );
        assert_eq!(
            &content[block.start_offset..block.end_offset],
            &content["è\r\n".len()..]
        );
    }

    #[test]
    fn incomplete_blocks_are_ignored_but_still_unresolved() {
        let content = "<<<<<<< HEAD\nours\n=======\ntheirs\n";
        assert!(parse_conflict_blocks(content).is_empty());
        assert!(has_unresolved_markers(content));
        assert!(!has_unresolved_markers("<<<<<<<<< not a marker\n=======\n"));
    }

    #[test]
    fn the_snapshot_separates_its_parts() {
        let snapshot = |parts: [&[u8]; 2]| conflict_snapshot(parts);
        assert_ne!(snapshot([b"ab", b"c"]), snapshot([b"a", b"bc"]));
    }
}
