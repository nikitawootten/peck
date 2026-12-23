use std::cmp::Reverse;

use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};

/// The core's view of one target: enough to match, rank, and act on it.
#[derive(Debug, Clone)]
pub(super) struct Item {
    /// Hint label (typing it selects the item).
    pub label: String,
    /// Element center, output-local physical px.
    pub center: (i32, i32),
    /// Fuzzy-search haystack (element name + role).
    pub text: String,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Row {
    Header(&'static str),
    Item(usize),
}

/// The cursor indexes selectable items. Display rows also include section headers.
pub(super) struct Results {
    indices: Vec<usize>,
    hint_count: usize,
    matcher: Matcher,
}

impl Results {
    pub fn new(item_count: usize) -> Self {
        Self {
            indices: (0..item_count).collect(),
            hint_count: 0,
            matcher: Matcher::new(Config::DEFAULT),
        }
    }

    pub fn clear(&mut self) {
        self.indices.clear();
        self.hint_count = 0;
    }

    /// Rebuild the ordering and return the original item index of an exact hint.
    pub fn filter(&mut self, items: &[Item], query: &str) -> Option<usize> {
        self.clear();
        if query.is_empty() {
            self.indices.extend(0..items.len());
            return None;
        }

        let pattern = Pattern::parse(query, CaseMatching::Ignore, Normalization::Smart);
        let mut buf = Vec::new();
        let mut scored = Vec::new();
        let mut exact = None;
        for (index, item) in items.iter().enumerate() {
            if item.label.starts_with(query) {
                self.indices.push(index);
                if item.label == query && exact.is_none() {
                    exact = Some(index);
                }
            } else if let Some(score) =
                pattern.score(Utf32Str::new(&item.text, &mut buf), &mut self.matcher)
            {
                scored.push((Reverse(score), index));
            }
        }
        self.hint_count = self.indices.len();
        // Equal scores retain the original target priority.
        scored.sort_unstable();
        self.indices
            .extend(scored.into_iter().map(|(_, index)| index));
        exact
    }

    pub fn len(&self) -> usize {
        self.indices.len()
    }

    pub fn item(&self, cursor: usize) -> Option<usize> {
        self.indices.get(cursor).copied()
    }

    pub fn row_count(&self) -> usize {
        self.len()
            .checked_sub(1)
            .map_or(0, |last| self.row_for_cursor(last) + 1)
    }

    pub fn row_for_cursor(&self, cursor: usize) -> usize {
        if self.hint_count == 0 {
            cursor
        } else if cursor < self.hint_count {
            cursor + 1
        } else {
            cursor + 2
        }
    }

    pub fn row(&self, row: usize) -> Row {
        if self.hint_count == 0 {
            Row::Item(self.indices[row])
        } else if row == 0 {
            Row::Header("hints")
        } else if row <= self.hint_count {
            Row::Item(self.indices[row - 1])
        } else if row == self.hint_count + 1 {
            Row::Header("matches")
        } else {
            Row::Item(self.indices[row - 2])
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(label: &str, text: &str) -> Item {
        Item {
            label: label.into(),
            center: (0, 0),
            text: text.into(),
        }
    }

    fn assert_rows(results: &Results, rows: &[Row]) {
        assert_eq!(results.row_count(), rows.len());
        let mut cursor = 0;
        for (row, expected) in rows.iter().enumerate() {
            assert_eq!(&results.row(row), expected);
            if let Row::Item(index) = expected {
                assert_eq!(results.item(cursor), Some(*index));
                assert_eq!(results.row_for_cursor(cursor), row);
                cursor += 1;
            }
        }
        assert_eq!(results.len(), cursor);
        assert_eq!(results.item(cursor), None);
    }

    #[test]
    fn hint_matches_appear_once_before_equal_scoring_fuzzy_matches() {
        let items = [item("j", "Save"), item("s", "Save"), item("k", "Save")];
        let mut results = Results::new(items.len());
        assert_eq!(results.filter(&items, "s"), Some(1));
        assert_rows(
            &results,
            &[
                Row::Header("hints"),
                Row::Item(1),
                Row::Header("matches"),
                Row::Item(0),
                Row::Item(2),
            ],
        );
    }

    #[test]
    fn headers_follow_the_current_query() {
        let items = [item("sa", "Open"), item("sd", "Close")];
        let mut results = Results::new(items.len());
        assert_rows(&results, &[Row::Item(0), Row::Item(1)]);
        assert_eq!(results.filter(&items, "sa"), Some(0));
        assert_rows(&results, &[Row::Header("hints"), Row::Item(0)]);
        assert_eq!(results.filter(&items, "cl"), None);
        assert_rows(&results, &[Row::Item(1)]);
        assert_eq!(results.filter(&items, "xyz"), None);
        assert_rows(&results, &[]);
        assert_eq!(results.filter(&items, ""), None);
        assert_rows(&results, &[Row::Item(0), Row::Item(1)]);
    }
}
