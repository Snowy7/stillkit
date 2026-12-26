//! Caret stops for stillkit-drawn text fields (`el::text_input` when no RichEdit is attached):
//! where the caret stands before each character of one line, from DirectWrite's hit testing on
//! the line's cached layout (one layout, no re-shaping per character).

use windows::Win32::Graphics::DirectWrite::DWRITE_HIT_TEST_METRICS;

use super::Text;
use crate::TextStyle;

/// The caret's x (device px from the line's start) at every char boundary of `line`: one
/// entry per char, plus the end.
pub(crate) fn stops(text: &mut Text, line: &str, style: &TextStyle) -> Vec<f32> {
    let width = text.measure(line, style).0;
    let mut out = Vec::with_capacity(line.chars().count() + 1);
    let Some(layout) = text.layout(line, style) else {
        out.resize(line.chars().count() + 1, 0.0);
        return out;
    };
    let mut at = 0u32;
    for c in line.chars() {
        let (mut x, mut y) = (0.0, 0.0);
        let mut hit = DWRITE_HIT_TEST_METRICS::default();
        // SAFETY: a documented query on a live layout; the out pointers are locals.
        let ok = unsafe { layout.HitTestTextPosition(at, false, &mut x, &mut y, &mut hit) }.is_ok();
        out.push(if ok {
            x
        } else {
            out.last().copied().unwrap_or(0.0)
        });
        at += c.len_utf16() as u32;
    }
    out.push(if crate::el::rich::rtl(line) == Some(true) { 0.0 } else { width });
    out
}

/// The width, height and baseline of `line` in the slanted face used for drawing, and the
/// place of every char of it, its end last.
pub(crate) fn attributed(
    text: &mut Text,
    line: &str,
    style: &TextStyle,
    italic: bool,
) -> (f32, f32, f32, Vec<f32>) {
    use windows::Win32::Graphics::DirectWrite::{
        DWRITE_CLUSTER_METRICS, DWRITE_LINE_METRICS, DWRITE_TEXT_METRICS,
    };
    /// `DWRITE_CLUSTER_METRICS::isRightToLeft`.
    const FROM_RIGHT: u16 = 0x10;
    let Some(layout) = text.slanted(line, style, italic) else {
        return (0.0, 0.0, 0.0, vec![0.0]);
    };
    let mut metrics = DWRITE_TEXT_METRICS::default();
    let mut lines = [DWRITE_LINE_METRICS::default()];
    let mut clusters = vec![DWRITE_CLUSTER_METRICS::default(); line.encode_utf16().count()];
    let (mut count, mut made) = (0, 0);
    // SAFETY: the cached layout is live; a text has no more clusters than UTF-16 units, and
    // all output pointers refer to locals.
    unsafe {
        let _ = layout.GetMetrics(&mut metrics);
        let _ = layout.GetLineMetrics(Some(&mut lines), &mut count);
        let _ = layout.GetClusterMetrics(Some(&mut clusters), &mut made);
    }
    clusters.truncate(made as usize);
    let mut out = Vec::with_capacity(line.len() + 1);
    if clusters.iter().any(|c| c._bitfield & FROM_RIGHT != 0) {
        let mut at = 0;
        for c in line.chars() {
            let (mut x, mut y) = (0.0, 0.0);
            let mut hit = DWRITE_HIT_TEST_METRICS::default();
            // SAFETY: a documented query on a live layout; the out pointers are locals.
            let _ = unsafe { layout.HitTestTextPosition(at, false, &mut x, &mut y, &mut hit) };
            out.push(x);
            at += c.len_utf16() as u32;
        }
    } else {
        // Left to right, one pass over the clusters says the same as a hit test per char.
        let mut clusters = clusters.iter();
        let (mut x, mut width, mut at, mut end) = (0.0, 0.0, 0, 0);
        for c in line.chars() {
            while at >= end && let Some(cluster) = clusters.next() {
                x += width;
                width = cluster.width;
                end += usize::from(cluster.length);
            }
            out.push(x);
            at += c.len_utf16();
        }
    }
    out.push(metrics.widthIncludingTrailingWhitespace);
    (
        metrics.widthIncludingTrailingWhitespace,
        metrics.height,
        lines[0].baseline,
        out,
    )
}

#[test]
fn letters_stand_where_a_hit_test_puts_them() {
    let mut text = Text::new().unwrap();
    let style = TextStyle::new("Segoe UI", 15.0);
    for (line, italic) in [("AVAST office, fi\u{301}n", false), ("Emoji \u{1f600} and 漢字 mixed", true), ("مرحبا Glaze", false)] {
        let (width, _, _, places) = attributed(&mut text, line, &style, italic);
        let layout = text.slanted(line, &style, italic).unwrap().clone();
        let mut at = 0;
        for (c, place) in line.chars().zip(&places) {
            let (mut x, mut y) = (0.0, 0.0);
            let mut hit = DWRITE_HIT_TEST_METRICS::default();
            // SAFETY: a documented query on a live layout; the out pointers are locals.
            unsafe { layout.HitTestTextPosition(at, false, &mut x, &mut y, &mut hit) }.unwrap();
            assert!((x - place).abs() < 0.01, "{c:?} of {line:?}: {place}, hit test {x}");
            at += c.len_utf16() as u32;
        }
        assert_eq!(places.last(), Some(&width));
    }
}
