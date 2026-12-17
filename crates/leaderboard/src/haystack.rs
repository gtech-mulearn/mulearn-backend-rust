//! Board search as one SIMD substring scan.
//!
//! Django filtered with `icontains` on each field, row by row in SQL. The
//! first port kept one folded key string per row and scanned them in a loop,
//! which chases 36,000 pointers per search. Here every row's folded fields
//! live in one contiguous buffer, rows and fields both separated by `\n`, and
//! `memchr::memmem` (SSE2/AVX2/NEON) scans the buffer in a single pass. A
//! needle never contains `\n`, so a hit can never span two fields.

use memchr::memmem::Finder;
use platform::search::fold;

/// Folded search fields of every row of a board.
#[derive(Debug, Default)]
pub struct Haystack {
    text: String,
    starts: Vec<u32>,
}

impl Haystack {
    /// Appends the next row; each field is folded, any `\n` inside it is kept
    /// as a field break, as Django's per-field match would see it.
    pub fn push(&mut self, fields: &[&str]) {
        if !self.starts.is_empty() {
            self.text.push('\n');
        }
        self.starts.push(u32::try_from(self.text.len()).unwrap_or(u32::MAX));
        for (i, field) in fields.iter().enumerate() {
            if i > 0 {
                self.text.push('\n');
            }
            self.text.push_str(&fold(field));
        }
    }

    /// Number of rows.
    pub fn len(&self) -> usize {
        self.starts.len()
    }

    /// True when there are no rows.
    pub fn is_empty(&self) -> bool {
        self.starts.is_empty()
    }

    /// Row indexes where some field contains the folded `search`, in board
    /// order; `None` matches every row.
    ///
    /// ```
    /// let mut h = leaderboard::haystack::Haystack::default();
    /// h.push(&["José Thomas", "jose-1@mulearn"]);
    /// h.push(&["Ann", "ann-2@mulearn"]);
    /// assert_eq!(h.matching(Some("JOSÉ")), vec![0]);
    /// assert_eq!(h.matching(Some("mulearn")), vec![0, 1]);
    /// ```
    pub fn matching(&self, search: Option<&str>) -> Vec<u32> {
        let all = || (0..self.len()).map(|i| u32::try_from(i).unwrap_or(u32::MAX)).collect();
        let Some(search) = search else { return all() };
        let needle = fold(search);
        if needle.is_empty() {
            return all();
        }
        if needle.contains('\n') {
            return Vec::new();
        }
        let finder = Finder::new(needle.as_bytes());
        let text = self.text.as_bytes();
        let mut hits = Vec::new();
        let mut from = 0;
        while let Some(at) = finder.find(&text[from..]) {
            let pos = from + at;
            let row = self.starts.partition_point(|&s| s as usize <= pos) - 1;
            hits.push(u32::try_from(row).unwrap_or(u32::MAX));
            // One hit per row: continue at the next row.
            match self.starts.get(row + 1) {
                Some(&next) => from = next as usize,
                None => break,
            }
        }
        hits
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn board(rows: &[[&str; 2]]) -> Haystack {
        let mut h = Haystack::default();
        for r in rows {
            h.push(r);
        }
        h
    }

    #[test]
    fn fields_match_separately_and_rows_once() {
        let h = board(&[["jose thomas", "jose-thomas-1@mulearn"], ["ann", "ann-2@mulearn"], ["", ""]]);
        assert_eq!(h.matching(Some("JOSÉ")), vec![0]);
        assert_eq!(h.matching(Some("s\nj")), Vec::<u32>::new());
        assert_eq!(h.matching(Some("mulearn")), vec![0, 1]);
        assert_eq!(h.matching(Some("thomas")), vec![0]);
        assert_eq!(h.matching(Some("ann-2@mulearn")), vec![1]);
        assert_eq!(h.matching(None), vec![0, 1, 2]);
        assert_eq!(h.matching(Some("")), vec![0, 1, 2]);
        assert_eq!(h.len(), 3);
        assert!(!h.is_empty());
        assert_eq!(Haystack::default().matching(Some("a")), Vec::<u32>::new());
    }

    proptest! {
        /// Same rows as the per-row, per-field loop it replaced.
        #[test]
        fn agrees_with_a_per_field_scan(
            rows in proptest::collection::vec(("[a-cé\\n ]{0,6}", "[a-c@-]{0,6}"), 0..30),
            needle in "[a-cé@\\n-]{0,3}",
        ) {
            let mut h = Haystack::default();
            for (a, b) in &rows {
                h.push(&[a.as_str(), b.as_str()]);
            }
            let folded = fold(&needle);
            let expected: Vec<u32> = rows
                .iter()
                .enumerate()
                .filter(|(_, (a, b))| {
                    [fold(a), fold(b)].iter().any(|f| f.split('\n').any(|part| part.contains(folded.as_str())))
                })
                .map(|(i, _)| i as u32)
                .collect();
            prop_assert_eq!(h.matching(Some(&needle)), expected);
        }
    }
}
