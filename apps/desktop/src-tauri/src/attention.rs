//! How the app gets the user's attention from outside its window: the
//! system's own notifications, and the count of unread inbox entries on
//! the app's icon.

use tauri::{AppHandle, Manager, UserAttentionType};
use tauri_plugin_notification::NotificationExt;

/// As much of an agent's words as a notification shows.
const TITLE: usize = 100;
const BODY: usize = 240;

/// One line of plain text. What agents write is not trusted: some Linux
/// desktops read markup, links included, in a notification.
fn plain(s: &str, most: usize) -> String {
    let line = s.split_whitespace().collect::<Vec<_>>().join(" ");
    let line = line.replace('<', "\u{2039}").replace('>', "\u{203a}");
    if line.chars().count() <= most {
        return line;
    }
    line.chars().take(most - 1).chain(['\u{2026}']).collect()
}

/// Shows a notification, unless the user is looking at the app.
#[tauri::command]
pub fn notify(app: AppHandle, title: &str, body: &str, urgent: bool) -> Result<(), String> {
    let Some(main) = app.get_webview_window("main") else {
        return Ok(());
    };
    // In any of its windows but the island, which lies over other apps.
    let looks = app.webview_windows().iter().any(|(name, w)| {
        name != "island" && w.is_focused().unwrap_or(false) && !w.is_minimized().unwrap_or(false)
    });
    if looks {
        return Ok(());
    }
    if urgent {
        let _ = main.request_user_attention(Some(UserAttentionType::Informational));
    }
    app.notification()
        .builder()
        .title(plain(title, TITLE))
        .body(plain(body, BODY))
        .show()
        .map_err(|e| e.to_string())
}

/// Puts `count` on the app's icon; 0 takes it away.
#[tauri::command]
pub fn badge(app: AppHandle, count: u32) -> Result<(), String> {
    let Some(main) = app.get_webview_window("main") else {
        return Ok(());
    };
    // Windows has no number of its own for this, only a small picture.
    #[cfg(windows)]
    let done = main.set_overlay_icon(
        (count > 0).then(|| tauri::image::Image::new_owned(picture(count), SIDE, SIDE)),
    );
    #[cfg(not(windows))]
    let done = main.set_badge_count((count > 0).then_some(i64::from(count)));
    done.map_err(|e| e.to_string())
}

#[cfg(any(windows, test))]
const SIDE: u32 = 32;

/// The digits and a plus, three by five, a row per number.
#[cfg(any(windows, test))]
const GLYPHS: [[u8; 5]; 11] = [
    [0b111, 0b101, 0b101, 0b101, 0b111],
    [0b010, 0b110, 0b010, 0b010, 0b111],
    [0b111, 0b001, 0b111, 0b100, 0b111],
    [0b111, 0b001, 0b111, 0b001, 0b111],
    [0b101, 0b101, 0b111, 0b001, 0b001],
    [0b111, 0b100, 0b111, 0b001, 0b111],
    [0b111, 0b100, 0b111, 0b101, 0b111],
    [0b111, 0b001, 0b010, 0b010, 0b010],
    [0b111, 0b101, 0b111, 0b101, 0b111],
    [0b111, 0b101, 0b111, 0b001, 0b111],
    [0b000, 0b010, 0b111, 0b010, 0b000],
];

/// `count` in dark on an amber disc, as RGBA; more than nine is `9+`.
#[cfg(any(windows, test))]
fn picture(count: u32) -> Vec<u8> {
    const DISC: [u8; 4] = [0xF5, 0xA5, 0x24, 0xFF];
    const INK: [u8; 4] = [0x0A, 0x0A, 0x0B, 0xFF];
    let (shown, scale): (&[usize], usize) = match count {
        0..=9 => (&[count as usize], 4),
        _ => (&[9, 10], 3),
    };
    let side = SIDE as usize;
    let wide = (shown.len() * 4 - 1) * scale;
    let (left, top) = ((side - wide) / 2, (side - 5 * scale) / 2);
    let mut px = vec![0; side * side * 4];
    for y in 0..side {
        for x in 0..side {
            // Twice the distance to the middle, so it stays whole numbers.
            let (dx, dy) = ((2 * x + 1).abs_diff(side), (2 * y + 1).abs_diff(side));
            if dx * dx + dy * dy > side * side {
                continue;
            }
            let ink = x >= left && y >= top && {
                let (col, row) = ((x - left) / scale, (y - top) / scale);
                row < 5
                    && col % 4 < 3
                    && shown
                        .get(col / 4)
                        .is_some_and(|g| GLYPHS[*g][row] & (0b100 >> (col % 4)) != 0)
            };
            let at = (y * side + x) * 4;
            px[at..at + 4].copy_from_slice(if ink { &INK } else { &DISC });
        }
    }
    px
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_agent_s_words_stay_words() {
        assert_eq!(
            plain("a\n  <b>c</b>", 99),
            "a \u{2039}b\u{203a}c\u{2039}/b\u{203a}"
        );
        assert_eq!(plain("abcdef", 4), "abc\u{2026}");
        assert_eq!(plain("abcd", 4), "abcd");
    }

    #[test]
    fn the_count_is_drawn_and_each_reads_differently() {
        let mut seen = std::collections::HashSet::new();
        for n in 1..=10 {
            let p = picture(n);
            assert_eq!(p.len(), (SIDE * SIDE * 4) as usize);
            assert_eq!(p[3], 0, "its corners are clear");
            assert!(seen.insert(p), "{n} looks like another");
        }
        assert_eq!(picture(10), picture(4_000_000_000));
    }
}
