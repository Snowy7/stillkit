//! Attributed display text. Runs retain plain text for document selection and copying.
use super::{
    El,
    element::{Paint, What},
    field::{Line, Shape},
};
use crate::{Op, Point, Rect, Rgba, Text, TextStyle, Theme};
use std::{ops::Range, sync::Arc};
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
/// A paragraph shaped once: the words of its runs and where each letter of them stands.
/// Setting them into lines of any width is arithmetic from here.
#[derive(Debug)]
pub(crate) struct Words {
    line: f32,
    baseline: f32,
    rtl: bool,
    /// Some word reads right to left, so words change places on their line.
    mixed: bool,
    styles: Vec<TextStyle>,
    words: Vec<Word>,
    /// The letters' places from the start of their word, a word's own end last.
    stops: Vec<f32>,
}

/// One word with the space after it, or one line break.
#[derive(Debug)]
struct Word {
    /// Its run, and its bytes there.
    run: usize,
    from: usize,
    to: usize,
    height: f32,
    baseline: f32,
    /// Where its letters are among the paragraph's.
    stops: usize,
    /// Shaped in one go with the words around it, as it can then be drawn.
    joined: bool,
    /// Read and drawn from the right: its letters' places fall, the space after it is last.
    left: bool,
}

pub(crate) fn words(text: &mut Text, runs: &[Run], base: &TextStyle, line: f32, scale: f32) -> Words {
    let shape = crate::platform::current::caret::attributed;
    let styles: Vec<TextStyle> = runs.iter().map(|run| run.style(base, scale)).collect();
    let (mut ascent, mut descent) = (0f32, 0f32);
    let faces: Vec<(f32, f32)> = runs
        .iter()
        .zip(&styles)
        .map(|(run, style)| {
            let (_, height, baseline, _) = shape(text, "Ag", style, run.italic);
            ascent = ascent.max(baseline);
            descent = descent.max(height - baseline);
            (height, baseline)
        })
        .collect();
    let line = line.max(ascent + descent);
    let mut out = Words {
        line,
        baseline: (line - ascent - descent) / 2.0 + ascent,
        rtl: runs.iter().find_map(|run| rtl(&run.text)).unwrap_or(false),
        mixed: runs.iter().any(|run| reads_left(&run.text)),
        styles,
        words: Vec::new(),
        stops: Vec::new(),
    };
    for (at, run) in runs.iter().enumerate() {
        let (style, face) = (&out.styles[at], faces[at]);
        let mut from = 0;
        for stretch in run.text.split_inclusive(['\n', '\r']) {
            let text_end = stretch.trim_end_matches(['\n', '\r']);
            // Words of one face are shaped together. One with letters from another font, or
            // read from the right, has a height and an order of its own.
            let whole = (!text_end.is_empty() && !reads_left(text_end))
                .then(|| shape(text, text_end, style, run.italic))
                .filter(|(_, height, baseline, _)| (height - face.0).abs() < 0.01 && (baseline - face.1).abs() < 0.01);
            let mut letters = 0;
            for word in pieces(stretch) {
                let to = from + word.len();
                let stops = out.stops.len();
                let (mut height, mut baseline) = face;
                let left = rtl(word).unwrap_or(out.rtl) && whole.is_none();
                if let Some((_, _, _, xs)) = &whole {
                    let count = word.chars().count();
                    // A line break comes after the last letter shaped.
                    let xs = xs.get(letters..=letters + count).unwrap_or(&[]);
                    out.stops.extend(xs.iter().map(|x| x - xs[0]));
                    letters += count;
                } else if !word.starts_with(['\n', '\r']) {
                    let (h, b, xs) = alone(text, word, style, run.italic, left);
                    (height, baseline) = (h, b);
                    out.stops.extend(xs);
                }
                out.words.push(Word { run: at, from, to, height, baseline, stops, joined: whole.is_some(), left });
                from = to;
            }
        }
    }
    out
}

/// The height, baseline and letters' places of a word drawn by itself: its ink from zero, then
/// the space after it, whichever way it is read.
fn alone(text: &mut Text, word: &str, style: &TextStyle, italic: bool, left: bool) -> (f32, f32, Vec<f32>) {
    let shape = crate::platform::current::caret::attributed;
    let ink = word.trim_end();
    if ink.is_empty() {
        let (_, height, baseline, xs) = shape(text, word, style, italic);
        return (height, baseline, xs);
    }
    let (width, height, baseline, mut xs) = shape(text, &marked(ink, left), style, italic);
    if left {
        // The marks around it have places too.
        xs.remove(0);
        xs.truncate(ink.chars().count());
        xs.push(width);
    }
    if ink.len() < word.len() {
        xs.push(width + shape(text, &word[ink.len()..], style, italic).0);
    }
    (height, baseline, xs)
}

/// `word` as it is drawn: between marks that say to read it from the right if `left`.
fn marked(word: &str, left: bool) -> std::borrow::Cow<'_, str> {
    if left { format!("\u{202b}{word}\u{202c}").into() } else { word.into() }
}

/// Sets `words` of `runs` into lines `width` wide.
pub(crate) fn layout(text: &mut Text, words: &Words, runs: &[Run], width: f32) -> Layout {
    let line = words.line;
    let mut out = Layout {
        shape: Shape {
            lines: Vec::new(),
            line,
        },
        fragments: Vec::new(),
        rtl: words.rtl,
    };
    let (mut x, mut offset, mut start) = (0.0, 0, 0);
    let mut stops = vec![(0, 0.0)];
    let mut drawn = String::new();
    // The run and bytes the last fragment holds, while the next word may join it.
    let mut last: Option<(usize, usize, usize)> = None;
    let close = |out: &mut Layout, last: &mut Option<(usize, usize, usize)>| {
        if let (Some((run, from, to)), Some(fragment)) = (last.take(), out.fragments.last_mut()) {
            fragment.run.text = runs[run].text[from..to].into();
        }
    };
    for word in &words.words {
        let run = &runs[word.run];
        let label = &run.text[word.from..word.to];
        if label == "\r" {
            offset += 1;
            continue;
        }
        if label == "\n" {
            close(&mut out, &mut last);
            out.shape.lines.push(Line {
                start,
                end: offset,
                stops: std::mem::take(&mut stops),
                drawn: std::mem::take(&mut drawn).into(),
            });
            offset += 1;
            start = offset;
            x = 0.0;
            stops.push((offset, 0.0));
            continue;
        }
        let xs = &words.stops[word.stops..word.stops + label.chars().count() + 1];
        let parts = if xs[xs.len() - 1] > width.max(1.0) { broken(label, xs, word.left, width, x) } else { vec![(0..label.len(), 0..xs.len() - 1)] };
        for (bytes, letters) in parts {
            let part = &label[bytes.clone()];
            let (mut height, mut baseline) = (word.height, word.baseline);
            let own;
            let mut xs = &xs[letters.start..=letters.end];
            if !word.joined && part.len() < label.len() {
                // Shaped as it will be drawn, so letters keep joining inside each part.
                (height, baseline, own) = alone(text, part, &words.styles[word.run], run.italic, word.left);
                xs = &own;
            }
            // What was shaped alone starts at zero, though maybe not with its first letter.
            let zero = if word.joined { xs[0] } else { 0.0 };
            let w = xs[xs.len() - 1] - zero;
            if x > 0.0 && x + w > width && !part.chars().all(char::is_whitespace) {
                close(&mut out, &mut last);
                out.shape.lines.push(Line {
                    start,
                    end: offset,
                    stops: std::mem::take(&mut stops),
                    drawn: std::mem::take(&mut drawn).into(),
                });
                start = offset;
                x = 0.0;
                stops.push((offset, x));
            }
            for ((i, _), dx) in part.char_indices().zip(xs) {
                stops.push((offset + i, x + dx - zero));
            }
            let (from, to) = (word.from + bytes.start, word.from + bytes.end);
            match (&mut last, out.fragments.last_mut()) {
                (Some((same, _, end)), Some(fragment)) if word.joined && *same == word.run && *end == from => {
                    *end = to;
                    fragment.rect.right = x + w;
                }
                _ => {
                    close(&mut out, &mut last);
                    let line_at = out.shape.lines.len();
                    out.fragments.push(Fragment {
                        run: Run { text: "".into(), ..run.clone() },
                        source: word.run,
                        label: run.text.clone(),
                        line: line_at,
                        style: words.styles[word.run].clone(),
                        rect: Rect::new(x, line_at as f32 * line + words.baseline - baseline, w, height),
                    });
                    last = Some((word.run, from, to));
                    if !word.joined || words.mixed {
                        close(&mut out, &mut last);
                    }
                }
            }
            offset += part.len();
            x += w;
            stops.push((offset, x));
            drawn.push_str(part);
        }
    }
    close(&mut out, &mut last);
    out.shape.lines.push(Line {
        start,
        end: offset,
        stops,
        drawn: drawn.into(),
    });
    arrange(&mut out);
    out
}

/// Whether some of `text` reads right to left.
pub(crate) fn reads_left(text: &str) -> bool {
    !text.is_ascii() && text.chars().any(|c| rtl(c.encode_utf8(&mut [0; 4])) == Some(true))
}

/// The direction of a text's first letter that has one, right to left being `true`.
pub(crate) fn rtl(text: &str) -> Option<bool> {
    text.chars().find_map(|c| match c {
        '\u{660}'..='\u{669}' | '\u{6f0}'..='\u{6f9}' => None,
        '\u{590}'..='\u{8ff}' | '\u{fb1d}'..='\u{fdff}' | '\u{fe70}'..='\u{feff}' | '\u{10800}'..='\u{10fff}'
        | '\u{1e800}'..='\u{1efff}' => Some(true),
        c => c.is_alphabetic().then_some(false),
    })
}

/// Puts the words of every line in the order they are read, for paragraphs that are, or hold,
/// right-to-left text. The shaper has set each word itself; this places the words, and the
/// space after each: between two words read the same way it goes with them, between others
/// with the paragraph.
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
        let left: Vec<bool> = (0..count)
            .map(|i| {
                own[i].unwrap_or_else(|| {
                    let before = own[..i].iter().rev().find_map(|d| *d);
                    let after = own[i + 1..].iter().find_map(|d| *d);
                    if before == after { before.unwrap_or(base) } else { base }
                })
            })
            .collect();
        let space_left = |i: usize| if left.get(i + 1) == Some(&left[i]) { left[i] } else { base };
        // Where each word's letters are among the line's, and how wide its ink is.
        let mut letters = Vec::with_capacity(count);
        let mut at = 1;
        for word in words.iter() {
            let ink = word.run.text.trim_end().chars().count();
            let all = word.run.text.chars().count();
            let wide = if ink == all { word.rect.width() } else { line.stops[at + ink].1 - word.rect.left };
            letters.push((at, ink, all, if ink == 0 { 0.0 } else { wide }));
            at += all + 1;
        }
        // Words (`false`) and spaces (`true`) in the order they are read, by direction.
        let mut runs: Vec<(bool, Vec<(usize, bool)>)> = Vec::new();
        for i in 0..count {
            for (space, direction) in [(false, left[i]), (true, space_left(i))] {
                match runs.last_mut() {
                    Some((same, run)) if *same == direction => run.push((i, space)),
                    _ => runs.push((direction, vec![(i, space)])),
                }
            }
        }
        if base {
            runs.reverse();
        }
        let mut x = 0.0;
        let mut places = vec![[0.0; 2]; count];
        for (direction, mut run) in runs {
            if direction {
                run.reverse();
            }
            for (i, space) in run {
                places[i][usize::from(space)] = x;
                x += if space { words[i].rect.width() - letters[i].3 } else { letters[i].3 };
            }
        }
        for (i, word) in words.iter_mut().enumerate() {
            let (at, ink, all, wide) = letters[i];
            let ([word_x, space_x], space) = (places[i], word.rect.width() - wide);
            for stop in &mut line.stops[at..at + ink] {
                stop.1 += word_x - word.rect.left;
            }
            // Before the space, and past it: its far side is the one the reading comes to last.
            let ends = if space_left(i) { [space_x + space, space_x] } else { [space_x, space_x + space] };
            if ink < all {
                for n in 0..=all - ink {
                    line.stops[at + ink + n].1 = ends[0] + (ends[1] - ends[0]) * n as f32 / (all - ink) as f32;
                }
            } else {
                line.stops[at + all].1 = if left[i] { word_x } else { word_x + wide };
            }
            // Marks from the right are for words read so, and for signs in such a paragraph.
            let marks = own[i].unwrap_or(base);
            if ink < all && ink > 0 && space_left(i) == left[i] && marks == left[i] {
                // The space is next to its word: drawn, underlined and pressed with it.
                word.rect = Rect::new(word_x.min(space_x), word.rect.top, word.rect.width(), word.rect.height());
                word.run.text = marked(&word.run.text, marks).into();
            } else {
                let at = if ink == 0 { space_x } else { word_x };
                let width = if ink == 0 { space } else { wide };
                word.rect = Rect::new(at, word.rect.top, width, word.rect.height());
                word.run.text = marked(word.run.text.trim_end(), marks).into();
            }
        }
        // A line starts and ends at its own edges, whatever word is there: it is as wide as that.
        let ends = if base { [x, 0.0] } else { [0.0, x] };
        line.stops[0].1 = ends[0];
        if let Some(end) = line.stops.last_mut() {
            end.1 = ends[1];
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
    let width = || {
        let line = layout.shape.lines.get(fragment.line);
        line.map_or(0.0, |l| l.stops.iter().map(|s| s.1).fold(0.0, f32::max))
    };
    let left = match align {
        super::element::TextAlign::Start => rect.left,
        super::element::TextAlign::Center => rect.left + (rect.width() - width()) / 2.0,
        super::element::TextAlign::End => rect.right - width(),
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

/// The parts of a word wider than a line, as their bytes and letters: each as long as fits.
/// `xs` are its letters' places, `used` how far the line it starts on is taken.
fn broken(word: &str, xs: &[f32], left: bool, width: f32, used: f32) -> Vec<(Range<usize>, Range<usize>)> {
    let ink = word.trim_end().chars().count();
    // How far a reader has come at each letter.
    let place = |letter: usize| if left && letter < ink { xs[ink] - xs[letter] } else { xs[letter] };
    let mut out = Vec::new();
    let (mut start, mut previous) = ((0, 0), (0, 0));
    let mut used = used;
    for (at, grapheme) in word.grapheme_indices(true) {
        let here = (at + grapheme.len(), previous.1 + grapheme.chars().count());
        let advance = place(here.1) - place(start.1);
        if at == 0 && advance > width - used {
            used = 0.0;
        }
        let room = if out.is_empty() { width - used } else { width }.max(1.0);
        if advance > room && previous.0 > start.0 {
            out.push((start.0..previous.0, start.1..previous.1));
            start = previous;
        }
        previous = here;
    }
    if start.0 < word.len() {
        out.push((start.0..word.len(), start.1..xs.len() - 1));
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
        let shaped = words(&mut text, &runs, &base, 24.0, 1.0);
        let out = layout(&mut text, &shaped, &runs, 1000.0);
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
    #[cfg(windows)]
    #[test]
    fn a_space_stands_between_its_words_whichever_way_they_are_read() {
        let mut text = Text::new().unwrap();
        let base = TextStyle::new("Segoe UI", 16.0);
        let space = text.measure("a b", &base).0 - text.measure("ab", &base).0;
        // Where the ink of each word is, from the left: its letters alone, without the space.
        let mut set = |line: &str, width: f32| {
            let runs = [Run::new(line)];
            let shaped = words(&mut text, &runs, &base, 24.0, 1.0);
            let out = layout(&mut text, &shaped, &runs, width);
            let mut ink: Vec<(usize, f32, f32)> = Vec::new();
            for f in &out.fragments {
                let word = f.run.text.trim_matches(['\u{202b}', '\u{202c}']);
                let gap = if word.trim_end().len() < word.len() { space } else { 0.0 };
                let from_right = f.run.text.starts_with('\u{202b}');
                let (left, right) = (f.rect.left, f.rect.right);
                ink.push((f.line, left + if from_right { gap } else { 0.0 }, right - if from_right { 0.0 } else { gap }));
            }
            ink.sort_by(|a, b| (a.0, a.1).partial_cmp(&(b.0, b.1)).unwrap());
            (out, ink)
        };
        for line in ["وبعض English words في آخر", "with عربي inside it", "one عربي هنا two 42 ثم 7 three"] {
            let (_, ink) = set(line, 1000.0);
            assert_eq!(ink.len(), line.split(' ').count());
            for pair in ink.windows(2) {
                assert!((pair[1].1 - pair[0].2 - space).abs() < 1.0, "{line:?}: {pair:?}");
            }
        }
        // Every line is as wide as the words on it, so none is drawn past its edge.
        for (line, width) in [("هذه الصفحة الصفحة.", 70.0), ("وبعض English words في الوسط", 110.0), ("with عربي inside it", 60.0)] {
            let (out, ink) = set(line, width);
            assert!(out.shape.lines.len() > 1);
            for (n, line) in out.shape.lines.iter().enumerate() {
                let wide = line.stops.iter().map(|s| s.1).fold(0.0, f32::max);
                let last = ink.iter().rfind(|w| w.0 == n).unwrap();
                assert!((0.0..=space + 1.0).contains(&(wide - last.2)), "{last:?} on a line {wide} wide");
                assert!(line.stops.iter().all(|s| s.1 >= 0.0));
            }
        }
    }
    #[cfg(windows)]
    #[test]
    fn words_shaped_together_are_set_like_words_alone() {
        let mut text = Text::new().unwrap();
        let base = TextStyle::new("Segoe UI", 15.0);
        let runs = [
            Run::new("A paragraph of several "),
            Run::new("bold words ").bold(),
            Run::new("and a_very_long_word_without_any_room_to_break_it.\nThen more, 漢字 too."),
        ];
        let shaped = words(&mut text, &runs, &base, 22.0, 1.0);
        for width in [1000.0, 180.0, 60.0] {
            let set = layout(&mut text, &shaped, &runs, width);
            // Nothing is lost, and only a space may hang past the edge.
            let whole: String = set.shape.lines.iter().map(|l| &*l.drawn).collect();
            assert_eq!(whole, runs.iter().map(|r| &*r.text).collect::<String>().replace('\n', ""));
            for line in &set.shape.lines {
                let ink = line.drawn.trim_end().chars().count();
                assert!(line.stops[ink + 1].1 <= width + 0.5, "{:?} at {width}", line.drawn);
            }
            for f in &set.fragments {
                let alone = text.measure(&f.run.text, &f.style).0;
                assert!((alone - f.rect.width()).abs() < 1.0, "{:?} is {alone}, not {}", f.run.text, f.rect.width());
            }
        }
        // One piece per run and line, except words that need another font.
        let one = layout(&mut text, &shaped, &runs, 1000.0);
        let first: Vec<_> = one.fragments.iter().filter(|f| f.line == 0).map(|f| &*f.run.text).collect();
        assert_eq!(first.len(), 3, "{first:?}");
        // Tried at no width at all, every letter gets a line.
        let least = layout(&mut text, &shaped, &runs[..], 1.0);
        assert!(least.shape.lines.iter().all(|l| l.drawn.trim_end().chars().count() <= 1));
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

