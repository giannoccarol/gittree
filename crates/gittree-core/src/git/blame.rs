//! Parser for `git blame --line-porcelain`.

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BlameRow {
    pub hash: String,
    pub original_line: u32,
    pub final_line: u32,
    pub author: String,
    pub summary: String,
    pub text: String,
}

pub fn parse_blame(raw: &str) -> Vec<BlameRow> {
    let mut rows: Vec<BlameRow> = Vec::new();
    let mut in_header = false;
    for line in raw.split('\n') {
        if let Some(text) = line.strip_prefix('\t') {
            if let Some(row) = rows.last_mut().filter(|_| in_header) {
                row.text = text.strip_suffix('\r').unwrap_or(text).to_owned();
            }
            in_header = false;
        } else if !in_header {
            if let Some(row) = parse_header(line) {
                rows.push(row);
                in_header = true;
            }
        } else if let Some(row) = rows.last_mut() {
            if let Some(author) = line.strip_prefix("author ") {
                row.author = author.to_owned();
            } else if let Some(summary) = line.strip_prefix("summary ") {
                row.summary = summary.to_owned();
            }
        }
    }
    rows
}

fn parse_header(line: &str) -> Option<BlameRow> {
    let mut fields = line.trim_end().split(' ');
    let hash = fields.next()?;
    if !matches!(hash.len(), 40 | 64) || !hash.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    Some(BlameRow {
        hash: hash.to_owned(),
        original_line: fields.next()?.parse().ok()?,
        final_line: fields.next()?.parse().ok()?,
        ..Default::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_one_row_per_line() {
        let (a, b) = ("a".repeat(40), "b".repeat(40));
        let raw = format!(
            "{a} 1 1 2\nauthor Ada\nsummary First\nfilename f\n\tauthor of nothing\n\
             {a} 2 2\nauthor Ada\nsummary First\nfilename f\n\t\n\
             {b} 9 3 1\nauthor Bob\nsummary Second\nfilename f\n\tend\n"
        );
        let rows = parse_blame(&raw);
        assert_eq!(rows.len(), 3);
        assert_eq!(
            (rows[0].author.as_str(), rows[0].text.as_str()),
            ("Ada", "author of nothing")
        );
        assert_eq!((rows[1].final_line, rows[1].text.as_str()), (2, ""));
        assert_eq!((rows[2].original_line, rows[2].final_line), (9, 3));
        assert_eq!(rows[2].summary, "Second");
    }

    #[test]
    fn empty_output_has_no_rows() {
        assert!(parse_blame("").is_empty());
    }
}
