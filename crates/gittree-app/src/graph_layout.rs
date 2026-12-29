//! Places commits on the lanes of the graph.

use gittree_core::git::GraphCommit;
use std::sync::Arc;

#[derive(Debug, Clone)]
pub struct Row {
    pub commit: Arc<GraphCommit>,
    pub lane: usize,
    /// A line reaches the commit from above.
    pub incoming: bool,
    /// Other lanes that only pass by.
    pub passing: Vec<usize>,
    /// Lanes of the parents, from the first one.
    pub parents: Vec<usize>,
}

/// Continues from one page of history to the next.
#[derive(Debug, Clone, Default)]
pub struct Layout {
    /// The commit each lane waits for.
    lanes: Vec<Option<String>>,
    /// Lanes used so far.
    pub width: usize,
}

impl Layout {
    pub fn place(&mut self, commit: Arc<GraphCommit>) -> Row {
        let waiting = |lanes: &[Option<String>], hash: &str| {
            lanes.iter().position(|lane| lane.as_deref() == Some(hash))
        };
        let known = waiting(&self.lanes, &commit.hash);
        let lane = known.unwrap_or_else(|| self.free_lane());
        let passing = self.lanes.iter().enumerate();
        let passing = passing.filter(|(index, waits)| *index != lane && waits.is_some());
        let passing = passing.map(|(index, _)| index).collect();
        self.lanes[lane] = None;
        let mut parents = Vec::with_capacity(commit.parents.len());
        for (index, parent) in commit.parents.iter().enumerate() {
            let target = waiting(&self.lanes, parent).unwrap_or_else(|| {
                let target = if index == 0 { lane } else { self.free_lane() };
                self.lanes[target] = Some(parent.clone());
                target
            });
            parents.push(target);
        }
        self.width = self.width.max(self.lanes.len());
        while self.lanes.last().is_some_and(Option::is_none) {
            self.lanes.pop();
        }
        Row {
            commit,
            lane,
            incoming: known.is_some(),
            passing,
            parents,
        }
    }

    fn free_lane(&mut self) -> usize {
        self.lanes
            .iter()
            .position(Option::is_none)
            .unwrap_or_else(|| {
                self.lanes.push(None);
                self.lanes.len() - 1
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(history: &[(&str, &[&str])]) -> Vec<Row> {
        let mut layout = Layout::default();
        let commits = history.iter().map(|(hash, parents)| {
            Arc::new(GraphCommit {
                hash: (*hash).to_owned(),
                parents: parents.iter().map(|parent| (*parent).to_owned()).collect(),
                author_name: String::new(),
                author_email: String::new(),
                date: 0,
                subject: String::new(),
            })
        });
        commits.map(|commit| layout.place(commit)).collect()
    }

    #[test]
    fn a_merge_opens_a_lane_and_the_common_parent_closes_it() {
        let rows = rows(&[
            ("m", &["a", "b"]),
            ("b", &["base"]),
            ("a", &["base"]),
            ("base", &[]),
        ]);
        assert_eq!((rows[0].lane, rows[0].incoming), (0, false));
        assert_eq!(rows[0].parents, [0, 1]);
        assert_eq!((rows[1].lane, rows[1].parents.as_slice()), (1, &[1][..]));
        assert_eq!(rows[1].passing, [0]);
        // `a` joins the lane that already waits for the common parent.
        assert_eq!((rows[2].lane, rows[2].parents.as_slice()), (0, &[1][..]));
        assert_eq!(
            (rows[3].lane, rows[3].incoming, rows[3].passing.len()),
            (1, true, 0)
        );
    }

    #[test]
    fn separate_histories_reuse_free_lanes() {
        let rows = rows(&[("a", &["b"]), ("x", &[]), ("b", &[]), ("y", &[])]);
        let lanes: Vec<_> = rows.iter().map(|row| row.lane).collect();
        assert_eq!(lanes, [0, 1, 0, 0]);
    }
}
