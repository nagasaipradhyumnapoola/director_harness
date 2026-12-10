//! Line-level three-way merge of text files.
//!
//! Each side's changes against the common base are hunks (a base range and
//! the lines that replace it). Hunks from both sides that do not touch are
//! applied together; hunks that overlap or touch form one region, which is
//! clean when both sides made the same change there and a conflict
//! otherwise. Touching hunks count as overlapping, as in Git: two edits on
//! adjacent lines are rarely independent.

use similar::{Algorithm, DiffOp, capture_diff_slices};

#[derive(Debug, Clone)]
struct Hunk {
    start: usize,
    end: usize,
    lines: Vec<String>,
}

fn hunks(base: &[&str], side: &[&str]) -> Vec<Hunk> {
    let mut out: Vec<Hunk> = Vec::new();
    for op in capture_diff_slices(Algorithm::Myers, base, side) {
        let (start, end, new) = match op {
            DiffOp::Equal { .. } => continue,
            DiffOp::Delete {
                old_index, old_len, ..
            } => (old_index, old_index + old_len, 0..0),
            DiffOp::Insert {
                old_index,
                new_index,
                new_len,
            } => (old_index, old_index, new_index..new_index + new_len),
            DiffOp::Replace {
                old_index,
                old_len,
                new_index,
                new_len,
            } => (
                old_index,
                old_index + old_len,
                new_index..new_index + new_len,
            ),
        };
        let lines: Vec<String> = side[new].iter().map(|s| (*s).to_owned()).collect();
        // Consecutive operations (a delete then an insert) form one hunk.
        if let Some(last) = out.last_mut()
            && last.end == start
        {
            last.end = end;
            last.lines.extend(lines);
            continue;
        }
        out.push(Hunk { start, end, lines });
    }
    out
}

/// `base[from..to]` with `hs` (inside that range) applied.
fn render(base: &[&str], from: usize, to: usize, hs: &[&Hunk]) -> Vec<String> {
    let mut out = Vec::new();
    let mut at = from;
    for h in hs {
        out.extend(base[at..h.start].iter().map(|s| (*s).to_owned()));
        out.extend(h.lines.iter().cloned());
        at = h.end;
    }
    out.extend(base[at..to].iter().map(|s| (*s).to_owned()));
    out
}

/// The result of merging one file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Merged {
    pub text: String,
    pub conflicts: usize,
}

/// Lines with their endings kept, so the merge reproduces the file exactly.
fn lines(s: &str) -> Vec<&str> {
    s.split_inclusive('\n').collect()
}

pub const OURS_MARK: &str = "<<<<<<< ";
pub const SPLIT_MARK: &str = "=======";
pub const THEIRS_MARK: &str = ">>>>>>> ";

/// Merges `ours` and `theirs`, both derived from `base`. Conflicts are
/// written with markers labelled `ours_label` and `theirs_label`.
pub fn merge(base: &str, ours: &str, theirs: &str, ours_label: &str, theirs_label: &str) -> Merged {
    let b = lines(base);
    let o = lines(ours);
    let t = lines(theirs);
    let ho = hunks(&b, &o);
    let ht = hunks(&b, &t);

    let mut out = String::new();
    let mut conflicts = 0;
    let mut at = 0;
    let (mut i, mut j) = (0, 0);
    while i < ho.len() || j < ht.len() {
        // Start a region with whichever hunk comes first.
        let first_ours = j >= ht.len() || (i < ho.len() && ho[i].start <= ht[j].start);
        let (mut lo, mut hi) = if first_ours {
            (ho[i].start, ho[i].end)
        } else {
            (ht[j].start, ht[j].end)
        };
        let (mut ro, mut rt): (Vec<&Hunk>, Vec<&Hunk>) = (Vec::new(), Vec::new());
        // Grow the region while a hunk of either side touches it.
        loop {
            let mut grew = false;
            while i < ho.len() && ho[i].start <= hi && ho[i].end >= lo {
                lo = lo.min(ho[i].start);
                hi = hi.max(ho[i].end);
                ro.push(&ho[i]);
                i += 1;
                grew = true;
            }
            while j < ht.len() && ht[j].start <= hi && ht[j].end >= lo {
                lo = lo.min(ht[j].start);
                hi = hi.max(ht[j].end);
                rt.push(&ht[j]);
                j += 1;
                grew = true;
            }
            if !grew {
                break;
            }
        }
        for l in &b[at..lo] {
            out.push_str(l);
        }
        let mine = render(&b, lo, hi, &ro);
        let other = render(&b, lo, hi, &rt);
        if rt.is_empty() || mine == other {
            out.extend(mine);
        } else if ro.is_empty() {
            out.extend(other);
        } else {
            conflicts += 1;
            let close = |out: &mut String| {
                if !out.is_empty() && !out.ends_with('\n') {
                    out.push('\n');
                }
            };
            out.push_str(&format!("{OURS_MARK}{ours_label}\n"));
            out.extend(mine);
            close(&mut out);
            out.push_str(&format!("{SPLIT_MARK}\n"));
            out.extend(other);
            close(&mut out);
            out.push_str(&format!("{THEIRS_MARK}{theirs_label}\n"));
        }
        at = hi;
    }
    for l in &b[at..] {
        out.push_str(l);
    }
    Merged {
        text: out,
        conflicts,
    }
}

/// Whether text still holds conflict markers this merge would write.
pub fn has_markers(text: &str) -> bool {
    let mut open = false;
    for l in text.lines() {
        if l.starts_with(OURS_MARK) {
            open = true;
        } else if open && l.starts_with(THEIRS_MARK) {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: &str = "a\nb\nc\nd\ne\nf\ng\n";

    #[test]
    fn separate_edits_merge_cleanly() {
        let ours = "A\nb\nc\nd\ne\nf\ng\n";
        let theirs = "a\nb\nc\nd\ne\nf\nG\nh\n";
        let m = merge(BASE, ours, theirs, "ours", "theirs");
        assert_eq!(m.conflicts, 0);
        assert_eq!(m.text, "A\nb\nc\nd\ne\nf\nG\nh\n");
    }

    #[test]
    fn the_same_edit_on_both_sides_is_clean() {
        let both = "a\nb\nC\nd\ne\nf\ng\n";
        let m = merge(BASE, both, both, "o", "t");
        assert_eq!((m.conflicts, m.text.as_str()), (0, both));
    }

    #[test]
    fn overlapping_edits_conflict_with_markers() {
        let ours = "a\nb\nOURS\nd\ne\nf\ng\n";
        let theirs = "a\nb\nTHEIRS\nd\ne\nf\ng\n";
        let m = merge(BASE, ours, theirs, "main", "feature");
        assert_eq!(m.conflicts, 1);
        assert_eq!(
            m.text,
            "a\nb\n<<<<<<< main\nOURS\n=======\nTHEIRS\n>>>>>>> feature\nd\ne\nf\ng\n"
        );
        assert!(has_markers(&m.text));
        assert!(!has_markers(ours));
    }

    #[test]
    fn deletions_and_insertions_combine() {
        let ours = "a\nc\nd\ne\nf\ng\n"; // b deleted
        let theirs = "a\nb\nc\nd\ne\nx\nf\ng\n"; // x inserted
        let m = merge(BASE, ours, theirs, "o", "t");
        assert_eq!((m.conflicts, m.text.as_str()), (0, "a\nc\nd\ne\nx\nf\ng\n"));
    }

    #[test]
    fn a_missing_final_newline_is_kept() {
        let m = merge("x\ny", "x\ny", "x\nz", "o", "t");
        assert_eq!((m.conflicts, m.text.as_str()), (0, "x\nz"));
        let c = merge("x\ny", "x\nq", "x\nz", "o", "t");
        assert_eq!(c.text, "x\n<<<<<<< o\nq\n=======\nz\n>>>>>>> t\n");
    }
}
