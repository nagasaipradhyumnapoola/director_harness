//! Output bounding: keep the head and the tail, drop the middle.
//! Errors and test summaries usually sit at the end of command output, so the
//! tail gets the larger share.

/// Returns `text` cut to at most about `max_bytes`, and whether it was cut.
pub fn bound(text: &str, max_bytes: usize) -> (String, bool) {
    if text.len() <= max_bytes {
        return (text.to_owned(), false);
    }
    let head_len = floor_char(text, max_bytes / 4);
    let tail_start = ceil_char(text, text.len() - (max_bytes - max_bytes / 4));
    let omitted = tail_start - head_len;
    let out = format!(
        "{}\n... [{omitted} bytes omitted] ...\n{}",
        &text[..head_len],
        &text[tail_start..]
    );
    (out, true)
}

fn floor_char(s: &str, mut i: usize) -> usize {
    while i > 0 && !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

fn ceil_char(s: &str, mut i: usize) -> usize {
    while i < s.len() && !s.is_char_boundary(i) {
        i += 1;
    }
    i
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_text_untouched() {
        assert_eq!(bound("abc", 10), ("abc".to_owned(), false));
    }

    #[test]
    fn keeps_head_and_tail_on_char_boundaries() {
        let text = "é".repeat(1000);
        let (out, cut) = bound(&text, 100);
        assert!(cut);
        assert!(out.starts_with('é') && out.ends_with('é'));
        assert!(out.contains("bytes omitted"));
    }
}
