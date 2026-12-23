//! Attributed display text. Runs retain plain text for document selection and copying.
use super::{
    El,
    element::{Paint, What},
    field::{Line, Shape},
};
use crate::{Op, Point, Rect, Rgba, Text, TextStyle, Theme};
use std::sync::Arc;
use unicode_segmentation::UnicodeSegmentation;

/// One attributed run in a paragraph. Unset properties inherit the element's face and ink.
#[derive(Debug, Clone, PartialEq)]
pub struct Run {
    /// Plain text, including any spaces between runs.
    pub text: Arc<str>,
    /// Font weight, 100 through 900.
    pub weight: Option<u16>,
    /// Italic face.
    pub italic: bool,
    /// Underline decoration.
    pub underline: bool,
    /// Strikethrough decoration.
    pub strike: bool,
    /// Explicit ink; otherwise inherits the element's colour.
    pub color: Option<Paint>,
    /// What is behind the words, as a highlighter leaves it.
    pub marker: Option<Paint>,
    /// Explicit font family.
    pub family: Option<Arc<str>>,
    /// Font size in design pixels.
    pub size: Option<f32>,
    /// Code face and a subtle background.
    pub code: bool,
    /// Link destination passed to `El::on_link` without opening it.
    pub link: Option<Arc<str>>,
}
impl Run {
    /// Starts an unstyled run.
    pub fn new(text: impl Into<Arc<str>>) -> Self {
        Self {
            text: text.into(),
            weight: None,
            italic: false,
            underline: false,
            strike: false,
            color: None,
            marker: None,
            family: None,
            size: None,
            code: false,
            link: None,
        }
    }
    /// Uses a heavier face.
    pub fn bold(mut self) -> Self {
        self.weight = Some(700);
        self
    }
    /// Uses an italic face.
    pub fn italic(mut self) -> Self {
        self.italic = true;
        self
    }
    /// Draws an underline.
    pub fn underline(mut self) -> Self {
        self.underline = true;
        self
    }
    /// Draws a strikethrough.
    pub fn strike(mut self) -> Self {
        self.strike = true;
        self
    }
    /// Uses code typography and background.
    pub fn code(mut self) -> Self {
        self.code = true;
        self
    }
    /// Identifies a link; activation is owned by the app.
    pub fn link(mut self, url: impl Into<Arc<str>>) -> Self {
        self.link = Some(url.into());
        self
    }

    /// Sets an explicit font weight.
    pub fn weight(mut self, weight: u16) -> Self {
        self.weight = Some(weight.clamp(100, 900));
        self
    }
    /// Sets an explicit foreground colour.
    pub fn color(mut self, color: impl Into<Paint>) -> Self {
        self.color = Some(color.into());
        self
    }
    /// Marks the words with a colour behind them.
    pub fn marker(mut self, color: impl Into<Paint>) -> Self {
        self.marker = Some(color.into());
        self
    }
    /// Sets an installed font family.
    pub fn family(mut self, family: impl Into<Arc<str>>) -> Self {
        self.family = Some(family.into());
        self
    }
    /// Sets the font size in design pixels.
    pub fn size(mut self, size: f32) -> Self {
        self.size = Some(size);
        self
    }
    /// Uses the platform's monospace face without a code background.
    pub fn mono(self) -> Self {
        self.family(if cfg!(windows) {
            "Consolas"
        } else if cfg!(target_os = "macos") {
            "Menlo"
        } else {
            "monospace"
        })
    }
    fn style(&self, base: &TextStyle, scale: f32) -> TextStyle {
        let mut style = base.clone();
        if let Some(weight) = self.weight {
            style.weight = weight.clamp(100, 900);
        }
        if let Some(size) = self.size.filter(|s| s.is_finite() && *s > 0.0) {
            style.size = size * scale;
        }
        if let Some(family) = &self.family {
            style.family = family.clone();
        } else if self.code {
            style.family = if cfg!(windows) {
                "Consolas"
            } else if cfg!(target_os = "macos") {
                "Menlo"
            } else {
                "monospace"
            }
            .into();
        }
        style
    }
}
/// A wrapping attributed paragraph. Add `.selectable()` to join document selection.
pub fn rich_text<S>(runs: impl IntoIterator<Item = Run>) -> El<S> {
    let runs: Vec<Run> = runs.into_iter().collect();
    let plain: String = runs.iter().map(|r| &*r.text).collect();
    let mut el = super::text(plain);
    if let What::Text {
        runs: out, wrap, ..
    } = &mut el.what
    {
        *out = runs;
        *wrap = Some(usize::MAX);
    }
    el
}
impl<S> El<S> {
    /// Receives a clicked link destination. The library performs no network or shell action.
    pub fn on_link(mut self, handler: impl Fn(&mut S, &str) + 'static) -> Self {
        self.on_link = Some(Arc::new(handler));
        self
    }
}
#[derive(Clone)]
pub(crate) struct Fragment {
    pub run: Run,
    pub source: usize,
    pub label: Arc<str>,
    pub line: usize,
    pub style: TextStyle,
    pub rect: Rect,
}
#[derive(Default)]
pub(crate) struct Layout {
    pub shape: Shape,
    pub fragments: Vec<Fragment>,
    /// The paragraph reads right to left: its lines start at the right edge.
    pub rtl: bool,
}
impl Layout {
    /// Where its lines sit for an element aligned `align`.
    pub fn align(&self, align: super::element::TextAlign) -> super::element::TextAlign {
        use super::element::TextAlign::{End, Start};
        match align {
            Start if self.rtl => End,
            End if self.rtl => Start,
            other => other,
        }
    }
}
/// Shapes contiguous word pieces through the platform's native shaper.
pub(crate) fn layout(
    text: &mut Text,
    runs: &[Run],
    base: &TextStyle,
    line: f32,
    scale: f32,
    width: f32,
) -> Layout {
    let (mut ascent, mut descent) = (0f32, 0f32);
    for run in runs {
        let (_, height, baseline, _) = crate::platform::current::caret::attributed(
            text,
            "Ag",
            &run.style(base, scale),
            run.italic,
        );
        ascent = ascent.max(baseline);
        descent = descent.max(height - baseline);
    }
    let line = line.max(ascent + descent);
    let baseline = (line - ascent - descent) / 2.0 + ascent;
    let mut out = Layout {
        shape: Shape {
            lines: Vec::new(),
            line,
        },
        fragments: Vec::new(),
        rtl: runs.iter().find_map(|run| rtl(&run.text)).unwrap_or(false),
    };
    let (mut x, mut y, mut offset, mut start) = (0.0, 0.0, 0, 0);
    let mut stops = vec![(0, 0.0)];
    let mut drawn = String::new();
    for (source, run) in runs.iter().enumerate() {
        let style = run.style(base, scale);
        for piece in pieces(&run.text) {
            if piece == "\r" {
                offset += 1;
                continue;
            }
            if piece.contains('\n') {
                for c in piece.chars() {
                    if c == '\n' {
                        out.shape.lines.push(Line {
                            start,
                            end: offset,
                            stops: std::mem::take(&mut stops),
                            drawn: std::mem::take(&mut drawn).into(),
                        });
                        offset += 1;
                        start = offset;
                        x = 0.0;
                        y += line;
                        stops.push((offset, 0.0));
                    } else {
                        offset += c.len_utf8();
                    }
                }
                continue;
            }
            let w = crate::platform::current::caret::attributed(text, piece, &style, run.italic).0;
            let pieces: Vec<&str> = if w > width.max(1.0) {
                break_word(text, piece, &style, run.italic, width, x)
            } else {
                vec![piece]
            };
            for part in pieces {
                let (w, h, run_baseline, xs) =
                    crate::platform::current::caret::attributed(text, part, &style, run.italic);
                if x > 0.0 && x + w > width && !part.chars().all(char::is_whitespace) {
                    out.shape.lines.push(Line {
                        start,
                        end: offset,
                        stops: std::mem::take(&mut stops),
                        drawn: std::mem::take(&mut drawn).into(),
                    });
                    start = offset;
                    x = 0.0;
                    y += line;
                    stops.push((offset, x));
                }
                for ((i, _), dx) in part.char_indices().zip(xs) {
                    stops.push((offset + i, x + dx));
                }
                let mut fragment = run.clone();
                fragment.text = part.into();
                out.fragments.push(Fragment {
                    run: fragment,
                    source,
                    label: run.text.clone(),
                    line: (y / line) as usize,
                    style: style.clone(),
                    rect: Rect::new(x, y + baseline - run_baseline, w, h),
                });
                offset += part.len();
                x += w;
                stops.push((offset, x));
                drawn.push_str(part);
            }
        }
    }
    out.shape.lines.push(Line {
        start,
        end: offset,
        stops,
        drawn: drawn.into(),
    });
    arrange(&mut out);
    out
}

/// The direction of a text's first letter that has one, right to left being `true`.
fn rtl(text: &str) -> Option<bool> {
    text.chars().find_map(|c| match c {
        '\u{660}'..='\u{669}' | '\u{6f0}'..='\u{6f9}' => None,
        '\u{590}'..='\u{8ff}' | '\u{fb1d}'..='\u{fdff}' | '\u{fe70}'..='\u{feff}' | '\u{10800}'..='\u{10fff}'
        | '\u{1e800}'..='\u{1efff}' => Some(true),
        c => c.is_alphabetic().then_some(false),
    })
}

/// Puts the words of every line in the order they are read, for paragraphs that are, or hold,
/// right-to-left text. The shaper has set each word itself; this places the words.
fn arrange(out: &mut Layout) {
    let base = out.rtl;
    if !base && !out.fragments.iter().any(|f| rtl(&f.run.text) == Some(true)) {
        return;
    }
    let mut first = 0;
    for (n, line) in out.shape.lines.iter_mut().enumerate() {
        let count = out.fragments[first..].iter().take_while(|f| f.line == n).count();
        let words = &mut out.fragments[first..first + count];
        first += count;
        if words.is_empty() {
            continue;
        }
        // A number or a sign goes with the words around it, or with the paragraph.
        let own: Vec<Option<bool>> = words.iter().map(|w| rtl(&w.run.text)).collect();
        let mut runs: Vec<(bool, Vec<usize>)> = Vec::new();
        for i in 0..count {
            let direction = own[i].unwrap_or_else(|| {
                let before = own[..i].iter().rev().find_map(|d| *d);
                let after = own[i + 1..].iter().find_map(|d| *d);
                if before == after { before.unwrap_or(base) } else { base }
            });
            match runs.last_mut() {
                Some((same, run)) if *same == direction => run.push(i),
                _ => runs.push((direction, vec![i])),
            }
        }
        if base {
            runs.reverse();
        }
        let mut x = 0.0;
        let mut moved = vec![0.0; count];
        for (direction, mut run) in runs {
            if direction {
                run.reverse();
            }
            for i in run {
                let word = &mut words[i];
                let w = word.rect.width();
                moved[i] = x - word.rect.left;
                word.rect = Rect::new(x, word.rect.top, w, word.rect.height());
                x += w;
            }
        }
        // Each word left its characters' places and its own end; the line begins with one more.
        let mut at = 1;
        for (i, word) in words.iter_mut().enumerate() {
            let places = word.run.text.chars().count() + 1;
            for stop in line.stops.iter_mut().skip(at).take(places) {
                stop.1 += moved[i];
            }
            at += places;
            if own[i].unwrap_or(base) && base || own[i] == Some(true) {
                // Inside these marks the space after a word is on its left, as it should be.
                word.run.text = format!("\u{202b}{}\u{202c}", word.run.text).into();
            }
        }
        if let Some(start) = line.stops.get(1).map(|s| s.1) {
            line.stops[0].1 = start;
        }
        if let Some(end) = line.stops.last_mut() {
            end.1 = if base { 0.0 } else { x };
        }
    }
}
pub(crate) fn paint(
    layout: &Layout,
    rect: Rect,
    ink: Rgba,
    theme: &Theme,
    align: super::element::TextAlign,
) -> Vec<Op> {
    let accent = super::token::ACCENT.resolve(theme);
    let mut ops = Vec::new();
    // Code and marked words have one chip per line and run, not one per word.
    let mut chip: Option<(usize, usize, Rect, Paint)> = None;
    let fill = |ops: &mut Vec<Op>, chip: Option<(usize, usize, Rect, Paint)>| {
        if let Some((_, _, rect, paint)) = chip {
            ops.push(Op::Fill {
                rect,
                radius: (rect.height() * 0.22).round(),
                color: paint.resolve(theme),
            });
        }
    };
    for fragment in &layout.fragments {
        let Some(paint) = fragment.run.marker.or(fragment.run.code.then_some(super::token::FILL)) else {
            continue;
        };
        let r = bounds(layout, fragment, rect, align);
        match &mut chip {
            Some((source, line, all, _)) if *source == fragment.source && *line == fragment.line => {
                all.left = all.left.min(r.left);
                all.right = all.right.max(r.right);
            }
            _ => fill(&mut ops, chip.replace((fragment.source, fragment.line, r, paint))),
        }
    }
    fill(&mut ops, chip);
    for fragment in &layout.fragments {
        let run = &fragment.run;
        let rect = bounds(layout, fragment, rect, align);
        let color = match run.color {
            Some(color) => color.resolve(theme),
            None if run.link.is_some() => accent,
            None => ink,
        };
        ops.push(Op::Emphasis {
            rect,
            text: run.text.clone(),
            style: fragment.style.clone(),
            color,
            italic: run.italic,
            strike: run.strike,
        });
        // A link in a colour of its own needs no line to be told from the words around it.
        if run.underline || run.link.is_some() && run.color.is_none() {
            ops.push(Op::Line {
                from: Point::new(rect.left, rect.bottom - 1.0),
                to: Point::new(rect.right, rect.bottom - 1.0),
                width: 1.0,
                color,
            });
        }
    }
    ops
}

pub(crate) fn bounds(
    layout: &Layout,
    fragment: &Fragment,
    rect: Rect,
    align: super::element::TextAlign,
) -> Rect {
    let width = layout
        .shape
        .lines
        .get(fragment.line)
        .map_or(0.0, |l| l.stops.iter().map(|s| s.1).fold(0.0, f32::max));
    let left = match align {
        super::element::TextAlign::Start => rect.left,
        super::element::TextAlign::Center => rect.left + (rect.width() - width) / 2.0,
        super::element::TextAlign::End => rect.right - width,
    };
    fragment.rect.offset(left, rect.top)
}

// Keep punctuation with its word; hard breaks remain separate from their preceding text.
fn pieces(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    for (at, c) in text.char_indices() {
        if c == '\n' || c == '\r' {
            if start < at {
                out.push(&text[start..at]);
            }
            out.push(&text[at..at + 1]);
            start = at + 1;
        } else if c.is_whitespace() && c != '\u{a0}' && c != '\u{202f}' {
            let end = at + c.len_utf8();
            out.push(&text[start..end]);
            start = end;
        }
    }
    if start < text.len() {
        out.push(&text[start..]);
    }
    out
}
// Shape each resulting line as a whole, preserving ligatures and joining inside long words.
fn break_word<'a>(
    text: &mut Text,
    word: &'a str,
    style: &TextStyle,
    italic: bool,
    width: f32,
    used: f32,
) -> Vec<&'a str> {
    let mut out = Vec::new();
    let first = word.graphemes(true).next().unwrap_or("");
    let first_width = crate::platform::current::caret::attributed(text, first, style, italic).0;
    let used = if first_width > width - used {
        0.0
    } else {
        used
    };
    let (mut start, mut previous) = (0, 0);
    for (at, grapheme) in word.grapheme_indices(true) {
        let end = at + grapheme.len();
        let room = if out.is_empty() { width - used } else { width }.max(1.0);
        let advance =
            crate::platform::current::caret::attributed(text, &word[start..end], style, italic).0;
        if advance > room && previous > start {
            out.push(&word[start..previous]);
            start = previous;
        }
        previous = end;
    }
    if start < word.len() {
        out.push(&word[start..]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(windows)]
    #[test]
    fn right_to_left_words_read_from_the_right_with_foreign_words_in_order() {
        let mut text = Text::new().unwrap();
        let base = TextStyle::new("Segoe UI", 16.0);
        let runs = [Run::new("افتح "), Run::new("Glaze Notes ").bold(), Run::new("الآن")];
        let out = layout(&mut text, &runs, &base, 24.0, 1.0, 1000.0);
        assert!(out.rtl);
        let left: Vec<f32> = out.fragments.iter().map(|f| f.rect.left).collect();
        // Read from the right: the first word, the English words left to right, the last word.
        assert!(left[0] > left[2] && left[2] > left[1] && left[1] > left[3], "{left:?}");
        assert_eq!(out.shape.lines[0].stops.last().unwrap().1, 0.0);
        // Every word is drawn inside its own place, its first letter at the right end of it.
        for f in out.fragments.iter().filter(|f| f.run.text.starts_with('\u{202b}')) {
            let edges = crate::platform::current::caret::attributed(&mut text, &f.run.text, &f.style, false).3;
            assert!((edges[1] - f.rect.width()).abs() < 1.0, "{:?} {:?}", f.run.text, f.rect);
        }
    }
    #[test]
    fn punctuation_stays_attached_and_hard_breaks_keep_their_offsets() {
        assert_eq!(
            pieces("let answer = 42;\nnext"),
            ["let ", "answer ", "= ", "42;", "\n", "next"]
        );
        assert_eq!(pieces("hello, world!"), ["hello, ", "world!"]);
    }
}

