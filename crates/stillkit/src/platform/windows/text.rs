//! Text through DirectWrite: text formats and laid-out strings, cached, so a label is shaped
//! once and redrawn from its `IDWriteTextLayout` while it stays on screen.
//!
//! Families are looked up in the system collection. Icon fonts are just families
//! ([`crate::icons`]); bundled TTFs (Lucide, Fluent UI System Icons, N6) will register into a
//! private collection searched first, with no change to this API.

use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasher, RandomState};
use std::sync::Arc;

use anyhow::{Context, Result};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_CLUSTER_METRICS, DWRITE_FACTORY_TYPE, DWRITE_FACTORY_TYPE_ISOLATED, DWRITE_FACTORY_TYPE_SHARED,
    DWRITE_FONT_AXIS_TAG_OPTICAL_SIZE, DWRITE_FONT_AXIS_TAG_WEIGHT,
    DWRITE_FONT_AXIS_VALUE, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_ITALIC,
    DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT, DWRITE_HIT_TEST_METRICS, DWRITE_LINE_METRICS,
    DWRITE_READING_DIRECTION_RIGHT_TO_LEFT, DWRITE_TEXT_METRICS,
    DWRITE_TEXT_RANGE, DWRITE_WORD_WRAPPING_NO_WRAP, DWRITE_WORD_WRAPPING_WRAP,
    DWriteCreateFactory, IDWriteFactory, IDWriteFactory6, IDWriteTextFormat, IDWriteTextLayout,
    IDWriteTextLayout1,
};
use windows::core::{BOOL, HSTRING, Interface, w};

pub use crate::text_style::{TextStyle, VARIABLE};
use crate::el::rich::{reads_left, rtl};
impl TextStyle {
    fn key(&self) -> FormatKey {
        FormatKey {
            family: self.family.clone(),
            size: self.size.to_bits(),
            weight: self.weight,
            tracking: self.tracking.to_bits(),
            optical: self.optical.to_bits(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct FormatKey {
    family: Arc<str>,
    size: u32,
    weight: u16,
    tracking: u32,
    optical: u32,
}

/// A laid-out string, its size, and when it was last used.
struct Laid {
    layout: IDWriteTextLayout,
    width: f32,
    height: f32,
    used: u64,
}

/// The text cache of one UI thread.
pub struct Text {
    factory: IDWriteFactory,
    formats: HashMap<FormatKey, IDWriteTextFormat>,
    /// By face, slant and text.
    layouts: HashMap<(FormatKey, bool, Arc<str>), Laid>,
    /// Counts lookups, to find the least recently used layouts.
    clock: u64,
    /// How many layouts to keep ([`MAX_LAYOUTS`] unless the app says otherwise).
    capacity: usize,
    /// How far the cache may grow by itself ([`Text::grow_to`]).
    most: usize,
    /// Hashes of layouts dropped lately. Of the last `missed` strings laid out, `returned` were
    /// among them: when most are, the window shows more than the cache holds.
    dropped: HashSet<u64>,
    missed: usize,
    returned: usize,
    hasher: RandomState,
}

/// A layout costs about 19 KB private (measured, docs/ui.md), so the cache keeps this many and
/// drops the least recently used half when full; a dropped one rebuilds in microseconds.
const MAX_LAYOUTS: usize = 64;

impl Text {
    /// Release a page's layouts and formats while keeping this thread's DirectWrite factory.
    pub fn clear_cache(&mut self) {
        self.layouts.clear();
        self.formats.clear();
        self.dropped = HashSet::new();
        (self.missed, self.returned) = (0, 0);
        self.clock = 0;
    }

    pub(crate) fn new() -> Result<Self> {
        Self::with_factory(DWRITE_FACTORY_TYPE_SHARED)
    }

    /// A private factory whose native font resources are released with this text context.
    pub(crate) fn isolated() -> Result<Self> {
        Self::with_factory(DWRITE_FACTORY_TYPE_ISOLATED)
    }

    fn with_factory(kind: DWRITE_FACTORY_TYPE) -> Result<Self> {
        // SAFETY: a documented factory call.
        let factory: IDWriteFactory =
            unsafe { DWriteCreateFactory(kind) }.context("DirectWrite")?;
        Ok(Self {
            factory,
            formats: HashMap::new(),
            layouts: HashMap::new(),
            clock: 0,
            capacity: MAX_LAYOUTS,
            most: MAX_LAYOUTS,
            dropped: HashSet::new(),
            missed: 0,
            returned: 0,
            hasher: RandomState::new(),
        })
    }

    pub(crate) fn factory(&self) -> &IDWriteFactory {
        &self.factory
    }

    /// Keeps up to `layouts` laid-out strings (about 19 KB each). A window that shows a few
    /// hundred labels at once (Studio) raises it so a frame never re-shapes its own text.
    pub fn set_capacity(&mut self, layouts: usize) {
        self.capacity = layouts.max(8);
        self.most = self.capacity;
    }

    /// Lets the cache grow to `layouts` strings, but only while a window shows more than it
    /// holds: a small window stays small, and a big one stops re-shaping its text every frame.
    pub fn grow_to(&mut self, layouts: usize) {
        self.most = layouts.max(self.capacity);
    }

    /// The width and height of `text` in `style`, in device pixels.
    pub fn measure(&mut self, text: &str, style: &TextStyle) -> (f32, f32) {
        self.laid(text, style, false)
            .map_or((0.0, 0.0), |l| (l.width, l.height))
    }

    /// `text` as it fits in `width` device pixels: whole, or cut with an ellipsis at the last
    /// character that fits (one hit test on its cached layout).
    pub fn fit(&mut self, text: &str, style: &TextStyle, width: f32) -> Arc<str> {
        if self.measure(text, style).0 <= width {
            return text.into();
        }
        let ellipsis = self.measure("…", style).0;
        if reads_left(text) {
            return self.fit_read(text, style, width, ellipsis);
        }
        let Some(layout) = self.layout(text, style) else {
            return text.into();
        };
        let (mut trailing, mut inside) = (BOOL(0), BOOL(0));
        let mut hit = DWRITE_HIT_TEST_METRICS::default();
        // SAFETY: a documented query on a live layout; the out pointers are locals.
        let position = unsafe {
            layout
                .HitTestPoint(
                    (width - ellipsis).max(0.0),
                    0.0,
                    &mut trailing,
                    &mut inside,
                    &mut hit,
                )
                .map_or(0, |()| hit.textPosition as usize)
        };
        let kept: String = char::decode_utf16(text.encode_utf16().take(position))
            .map(|c| c.unwrap_or('\u{FFFD}'))
            .collect();
        format!("{}…", kept.trim_end()).into()
    }

    /// [`fit`](Self::fit) for text with letters read from the right: what stands at the end of
    /// the room is not what is read last, so its letters are counted in the order they are read.
    fn fit_read(&mut self, text: &str, style: &TextStyle, width: f32, ellipsis: f32) -> Arc<str> {
        let mut clusters = vec![DWRITE_CLUSTER_METRICS::default(); text.encode_utf16().count()];
        let mut count = 0;
        let Some(layout) = self.layout(text, style) else { return text.into() };
        // SAFETY: the layout is live; a text has no more clusters than UTF-16 units.
        if unsafe { layout.GetClusterMetrics(Some(&mut clusters), &mut count) }.is_err() {
            return text.into();
        }
        let (mut room, mut kept) = (width - ellipsis, 0);
        for cluster in &clusters[..count as usize] {
            room -= cluster.width;
            if room < 0.0 {
                break;
            }
            kept += usize::from(cluster.length);
        }
        let mut units = 0;
        let end = text.char_indices().find(|(_, c)| {
            units += c.len_utf16();
            units > kept
        });
        let mut kept = &text[..end.map_or(text.len(), |(at, _)| at)];
        loop {
            let cut: Arc<str> = format!("{}…", kept.trim_end()).into();
            // The last letter of a word is wider than inside one.
            let Some((shorter, _)) = kept.char_indices().next_back() else { return cut };
            if self.measure(&cut, style).0 <= width {
                return cut;
            }
            kept = &kept[..shorter];
        }
    }

    /// `text` wrapped at word boundaries into lines `width` device pixels wide, at most `max`
    /// of them (the last cut with an ellipsis when more would follow). Line breaks are kept.
    pub fn lines(
        &mut self,
        text: &str,
        style: &TextStyle,
        width: f32,
        max: usize,
    ) -> Vec<Arc<str>> {
        let wide: Vec<u16> = text.encode_utf16().collect();
        let Some(format) = self.format(style) else {
            return vec![text.into()];
        };
        // SAFETY: documented calls on a layout made and dropped here; the out pointers and the
        // metrics buffer are locals that outlive them.
        let lengths: Vec<usize> = unsafe {
            let Ok(layout) = self
                .factory
                .CreateTextLayout(&wide, &format, width.max(1.0), 4096.0)
            else {
                return vec![text.into()];
            };
            let _ = layout.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP);
            let mut count = 0;
            let _ = layout.GetLineMetrics(None, &mut count);
            let mut metrics = vec![DWRITE_LINE_METRICS::default(); count as usize];
            if layout
                .GetLineMetrics(Some(&mut metrics), &mut count)
                .is_err()
            {
                return vec![text.into()];
            }
            metrics.iter().map(|m| m.length as usize).collect()
        };
        let mut lines = Vec::new();
        let mut start = 0;
        for (i, length) in lengths.iter().enumerate() {
            let end = (start + length).min(wide.len());
            let line = String::from_utf16_lossy(&wide[start..end]);
            let line = line.trim_end_matches(['\r', '\n']).trim_end();
            if lines.len() + 1 == max && i + 1 < lengths.len() {
                // The rest of the text in the last line, cut to fit.
                let rest = String::from_utf16_lossy(&wide[start..]).replace(['\r', '\n'], " ");
                let cut = self.fit(&format!("{} …", rest.trim_end()), style, width);
                lines.push(cut);
                break;
            }
            lines.push(line.into());
            start = end;
        }
        lines
    }

    /// The cached layout of `text` (made on first use).
    pub(crate) fn layout(&mut self, text: &str, style: &TextStyle) -> Option<&IDWriteTextLayout> {
        self.slanted(text, style, false)
    }

    /// The cached layout of `text`, in the italic face if `italic`. A layout forgets its shape
    /// when its face changes, so the two are kept apart.
    pub(crate) fn slanted(&mut self, text: &str, style: &TextStyle, italic: bool) -> Option<&IDWriteTextLayout> {
        self.laid(text, style, italic).map(|l| &l.layout)
    }

    /// Is `family` installed?
    pub fn has_family(&self, family: &str) -> bool {
        let mut fonts = None;
        let (mut index, mut exists) = (0u32, BOOL(0));
        // SAFETY: documented calls; the out pointers are valid locals.
        unsafe {
            self.factory
                .GetSystemFontCollection(&mut fonts, false)
                .is_ok()
                && fonts.is_some_and(|fonts| {
                    fonts
                        .FindFamilyName(&HSTRING::from(family), &mut index, &mut exists)
                        .is_ok()
                        && exists.as_bool()
                })
        }
    }

    /// Installed system families, for native font pickers. The caller may cache this list.
    pub fn families(&self) -> Vec<String> {
        let mut collection = None;
        let mut names = Vec::new();
        // SAFETY: DirectWrite owns the collection and localized strings; all output buffers
        // are sized by GetStringLength and remain live for the corresponding call.
        unsafe {
            if self.factory.GetSystemFontCollection(&mut collection, false).is_err() { return names; }
            let Some(collection) = collection else { return names };
            for i in 0..collection.GetFontFamilyCount() {
                let Ok(family) = collection.GetFontFamily(i) else { continue };
                let Ok(strings) = family.GetFamilyNames() else { continue };
                let (mut index, mut found) = (0, BOOL(0));
                let _ = strings.FindLocaleName(w!("en-us"), &mut index, &mut found);
                if !found.as_bool() { index = 0; }
                let Ok(len) = strings.GetStringLength(index) else { continue };
                let mut buffer = vec![0u16; len as usize + 1];
                if strings.GetString(index, &mut buffer).is_ok() {
                    names.push(String::from_utf16_lossy(&buffer[..len as usize]));
                }
            }
        }
        names.sort_by_cached_key(|s| s.to_lowercase());
        names.dedup();
        names
    }

    fn laid(&mut self, text: &str, style: &TextStyle, italic: bool) -> Option<&Laid> {
        self.clock += 1;
        let key = (style.key(), italic, Arc::<str>::from(text));
        match self.layouts.get_mut(&key) {
            Some(laid) => laid.used = self.clock,
            None => {
                self.missed += 1;
                self.returned += self.dropped.remove(&self.hasher.hash_one(&key)) as usize;
                if self.missed >= self.capacity {
                    if self.returned * 2 > self.missed {
                        self.capacity = (self.capacity * 2).min(self.most);
                    }
                    (self.missed, self.returned) = (0, 0);
                }
                if self.layouts.len() >= self.capacity {
                    self.evict();
                }
                let laid = self.make(text, style, italic)?;
                self.layouts.insert(key.clone(), laid);
            }
        }
        self.layouts.get(&key)
    }

    /// Drops the least recently used half of the layouts.
    fn evict(&mut self) {
        let mut ages: Vec<u64> = self.layouts.values().map(|l| l.used).collect();
        ages.sort_unstable();
        let cutoff = ages[ages.len() / 2];
        let grows = self.capacity < self.most;
        if self.dropped.len() > self.most * 2 {
            self.dropped.clear();
        }
        self.layouts.retain(|key, l| {
            let kept = l.used > cutoff;
            if grows && !kept {
                self.dropped.insert(self.hasher.hash_one(key));
            }
            kept
        });
    }

    fn make(&mut self, text: &str, style: &TextStyle, italic: bool) -> Option<Laid> {
        let format = self.format(style)?;
        let wide: Vec<u16> = text.encode_utf16().collect();
        // SAFETY: documented calls; DirectWrite copies the string; the out pointer is a local.
        unsafe {
            let layout = self
                .factory
                .CreateTextLayout(&wide, &format, 4096.0, 4096.0)
                .inspect_err(|e| log::debug!("text layout: {e}"))
                .ok()?;
            let range = DWRITE_TEXT_RANGE {
                startPosition: 0,
                length: wide.len() as u32,
            };
            if italic {
                let _ = layout.SetFontStyle(DWRITE_FONT_STYLE_ITALIC, range);
            }
            if style.tracking != 0.0
                && let Ok(layout) = layout.cast::<IDWriteTextLayout1>()
            {
                let _ = layout.SetCharacterSpacing(0.0, style.tracking, 0.0, range);
            }
            let mut metrics = DWRITE_TEXT_METRICS::default();
            if rtl(text) == Some(true) {
                let _ = layout.SetReadingDirection(DWRITE_READING_DIRECTION_RIGHT_TO_LEFT);
            }
            layout.GetMetrics(&mut metrics).ok()?;
            if rtl(text) == Some(true) {
                // Its line starts at the right of the box, which is where the text ends.
                let _ = layout.SetMaxWidth(metrics.widthIncludingTrailingWhitespace);
            }
            Some(Laid {
                layout,
                width: metrics.widthIncludingTrailingWhitespace,
                height: metrics.height,
                used: self.clock,
            })
        }
    }

    fn format(&mut self, style: &TextStyle) -> Option<IDWriteTextFormat> {
        let key = style.key();
        if let Some(format) = self.formats.get(&key) {
            return Some(format.clone());
        }
        // SAFETY: documented calls; the strings outlive them.
        let format = unsafe {
            if &*style.family == VARIABLE
                && let Ok(factory) = self.factory.cast::<IDWriteFactory6>()
            {
                let optical = if style.optical > 0.0 {
                    style.optical
                } else {
                    style.size * 0.75
                };
                let axes = [
                    DWRITE_FONT_AXIS_VALUE {
                        axisTag: DWRITE_FONT_AXIS_TAG_WEIGHT,
                        value: f32::from(style.weight),
                    },
                    DWRITE_FONT_AXIS_VALUE {
                        axisTag: DWRITE_FONT_AXIS_TAG_OPTICAL_SIZE,
                        value: optical,
                    },
                ];
                let made = factory
                    .CreateTextFormat(
                        &HSTRING::from(VARIABLE),
                        None,
                        &axes,
                        style.size,
                        w!("en-us"),
                    )
                    .and_then(|f| f.cast::<IDWriteTextFormat>());
                if let Ok(format) = made {
                    format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP).ok()?;
                    self.formats.insert(key, format.clone());
                    return Some(format);
                }
            }
            let format = self
                .factory
                .CreateTextFormat(
                    &HSTRING::from(&*style.family),
                    None,
                    DWRITE_FONT_WEIGHT(i32::from(style.weight)),
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    style.size,
                    w!("en-us"),
                )
                .inspect_err(|e| log::debug!("text format {}: {e}", style.family))
                .ok()?;
            // Views place text by its measured size; the layout box is only a limit.
            format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP).ok()?;
            format
        };
        self.formats.insert(key, format.clone());
        Some(format)
    }
}

impl crate::platform::TextSystem for Text {
    type Format = IDWriteTextFormat;
    type Layout = IDWriteTextLayout;
    fn format(&mut self, style: &TextStyle) -> Option<Self::Format> { self.format(style) }
    fn layout(&mut self, text: &str, style: &TextStyle) -> Option<&Self::Layout> { self.layout(text, style) }
    fn measure(&mut self, text: &str, style: &TextStyle) -> (f32, f32) { self.measure(text, style) }
    fn clear_cache(&mut self) { self.clear_cache() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_text_is_cut_with_an_ellipsis_and_wraps_into_bounded_lines() {
        let mut text = Text::new().unwrap();
        let style = TextStyle::new("Segoe UI", 13.0);
        assert_eq!(&*text.fit("Wi-Fi", &style, 500.0), "Wi-Fi", "fits whole");
        let long = "A notification title far too long for the row it is shown in";
        let cut = text.fit(long, &style, 120.0);
        assert!(cut.ends_with('…') && cut.len() < long.len(), "{cut}");
        assert!(text.measure(&cut, &style).0 <= 120.0 + 1.0);
        let lines = text.lines(&format!("{long}. {long}."), &style, 160.0, 2);
        assert_eq!(lines.len(), 2);
        assert!(lines[1].ends_with('…'), "{lines:?}");
        for line in &lines {
            assert!(text.measure(line, &style).0 <= 161.0, "{line}");
        }
        assert_eq!(
            text.lines("one\ntwo", &style, 400.0, 3).len(),
            2,
            "breaks kept"
        );
    }

    #[test]
    fn text_read_from_the_right_keeps_its_beginning_when_cut() {
        let mut text = Text::new().unwrap();
        let style = TextStyle::new("Segoe UI", 13.0);
        let long = "الاجتماع هل هو يوم الأحد أو يوم الاثنين القادم؟";
        let whole = text.measure(long, &style).0;
        for width in [60.0, 120.0, 180.0] {
            let cut = text.fit(long, &style, width);
            let kept = cut.strip_suffix('…').unwrap();
            assert!(long.starts_with(kept), "{cut}");
            let used = text.measure(&cut, &style).0;
            assert!(used <= width && used > width - 20.0, "{cut}: {used} of {width}");
            // The dots are where the text ends, at the left.
            let stops = crate::platform::current::caret::stops(&mut text, &cut, &style);
            assert!(stops[0] > used - 1.0 && *stops.last().unwrap() < 1.0, "{stops:?}");
        }
        assert_eq!(&*text.fit(long, &style, whole), long);
        let mixed = text.fit("Meeting الاجتماع هل هو يوم الأحد", &style, 100.0);
        assert!(mixed.starts_with("Meeting ال") && mixed.ends_with('…'), "{mixed}");
    }

    #[test]
    fn the_layout_cache_grows_only_while_a_window_needs_it() {
        let style = TextStyle::new("Segoe UI", 13.0);
        let frames = |text: &mut Text, labels: usize| {
            for _ in 0..12 {
                for i in 0..labels {
                    text.measure(&format!("Label {i}"), &style);
                }
            }
        };
        let mut text = Text::new().unwrap();
        text.grow_to(300);
        frames(&mut text, 60);
        assert_eq!(text.capacity, MAX_LAYOUTS, "a small window fits already");
        // New text all the time, as when a long list scrolls by, isn't a reason to keep more.
        for i in 0..2_000 {
            text.measure(&format!("Row {i}"), &style);
        }
        assert_eq!(text.capacity, MAX_LAYOUTS);
        frames(&mut text, 200);
        assert_eq!(text.capacity, 256);
        let before = text.clock;
        frames(&mut text, 200);
        assert!(
            text.layouts.values().filter(|l| l.used > before).count() == 200,
            "all of the window's text is kept"
        );
        frames(&mut text, 350);
        assert_eq!(text.capacity, 300, "never past its limit");
        assert!(text.layouts.len() <= 300);
    }

    #[test]
    fn the_layout_cache_stays_bounded_and_keeps_what_is_in_use() {
        let mut text = Text::new().unwrap();
        let style = TextStyle::new("Segoe UI", 13.0);
        let label = text.measure("View", &style);
        assert!(label.0 > 0.0 && label.1 > 0.0);
        for minute in 0..200 {
            text.measure(&format!("09:{minute:03}"), &style);
            text.measure("View", &style); // on screen the whole time
        }
        assert!(text.layouts.len() <= MAX_LAYOUTS);
        let kept = (style.key(), false, Arc::<str>::from("View"));
        assert!(
            text.layouts.contains_key(&kept),
            "the label in use survives"
        );
        assert_eq!(text.measure("View", &style), label);
    }
}

