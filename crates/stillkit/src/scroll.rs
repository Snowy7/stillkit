//! A scroll view's state: a pixel offset into content taller than its viewport.
//!
//! - **Fixed viewport.** The view gives the viewport (`Frame::scroll`); content outside it is
//!   clipped and its hits dropped. Headers and footers live outside the viewport and never
//!   move.
//! - **Precision touchpads** send small wheel deltas: they move the content by exactly that
//!   much, at once. A **wheel notch** (a multiple of 120) glides along the theme's scroll
//!   spring, which sets off at once: notches in quick succession never wait for each other.
//! - **How far** a notch goes is [`wheel_step`]: the system's lines per notch, and never past
//!   what was in sight.
//! - **The overlay scrollbar** sits inside the viewport's right edge, shows while scrolling and
//!   fades after the theme's idle time. While nothing moves, [`Scroll::tick`] asks for nothing
//!   (Rule 2).
//!
//! - **The bar can be held.** It shows as the pointer comes near, dragging it scrolls, and a press
//!   beside its thumb brings the thumb there ([`Scroll::pointer`]).
//!
//! The owner keeps a `Scroll`, feeds it [`Scroll::pointer`] and [`Scroll::wheel`], and redraws
//! when these or [`Scroll::tick`] say so. `view(&self)` may draw with it: the content's extent is recorded
//! through a `Cell` while drawing, so the next wheel clamps against what is on screen.

use std::cell::Cell;
use std::time::{Duration, Instant};

use crate::motion::Spring;
use crate::theme::{MotionTokens, Theme};
use crate::{Button, Event, Point, Rect};

/// Design px one wheel notch scrolls at the usual three lines, as far as browsers go.
pub const NOTCH: f32 = 100.0;
/// The most of a viewport one notch scrolls, so that some of it stays to read on from.
const PAGE: f32 = 0.85;

/// How far the wheel's `delta` (positive is up, 120 a notch) moves content down in a viewport
/// `viewport` device px long, at `s` device px per design px: by the lines per notch chosen in
/// the system's mouse settings, or by a page.
pub fn wheel_step(delta: i16, s: f32, viewport: f32) -> f32 {
    step(delta, crate::platform::current::host::wheel_lines(), s, viewport)
}

/// `lines` is `None` for a page per notch.
fn step(delta: i16, lines: Option<f32>, s: f32, viewport: f32) -> f32 {
    let page = viewport * PAGE;
    let notch = lines.map_or(page, |lines| (lines * NOTCH / 3.0 * s).min(page));
    -f32::from(delta) / 120.0 * notch
}

/// The frame interval while gliding or fading.
const FRAME: Duration = Duration::from_millis(8);

/// Design px from the view's edge in which the pointer can take hold of the bar, and how far
/// beyond it, where a list keeps some room to the edge of its window.
const REACH: f32 = 13.0;
const BEYOND: f32 = 10.0;

/// An overlay scrollbar as it lies on screen, and what a place on it means.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rail {
    /// The thumb, at the bar's usual thickness.
    pub thumb: Rect,
    /// Where the pointer can take hold.
    reach: Rect,
    /// Where the thumb begins at offset 0, and how far it can move.
    start: f32,
    room: f32,
    /// The furthest offset.
    max: f32,
    upright: bool,
}

impl Rail {
    /// The bar of a view `view` over `content` device px of content along its axis, scrolled to
    /// `offset`, at `s` device px per design px. `None` when the content fits.
    pub fn new(theme: &Theme, view: Rect, upright: bool, content: f32, offset: f32, s: f32) -> Option<Self> {
        let along = if upright { view.height() } else { view.width() };
        let max = content - along;
        if max <= 0.5 || along <= 0.0 {
            return None;
        }
        let m = theme.metrics;
        let px = |v: f32| (v * s).round().max(1.0);
        let (w, inset, least) = (px(m.scrollbar), px(m.scrollbar_inset), px(28.0));
        let track = (along - 2.0 * inset).max(0.0);
        let length = (track * along / content).max(least).min(track);
        let room = track - length;
        let at = room * (offset / max).clamp(0.0, 1.0);
        let reach = (REACH * s).min(if upright { view.width() } else { view.height() });
        let wide = reach + BEYOND * s;
        Some(if upright {
            Self {
                thumb: Rect::new(view.right - inset - w, (view.top + inset + at).round(), w, length.round()),
                reach: Rect::new(view.right - reach, view.top, wide, along),
                start: view.top + inset,
                room,
                max,
                upright,
            }
        } else {
            Self {
                thumb: Rect::new((view.left + inset + at).round(), view.bottom - inset - w, length.round(), w),
                reach: Rect::new(view.left, view.bottom - reach, along, wide),
                start: view.left + inset,
                room,
                max,
                upright,
            }
        })
    }

    /// Whether the pointer at `at` can take hold of it.
    pub fn near(&self, at: Point) -> bool {
        self.reach.contains(at)
    }

    /// The thumb to draw: thicker, away from the edge, while `wide` (near or held).
    pub fn drawn(&self, wide: bool, s: f32) -> Rect {
        let more = if wide { (2.0 * s).round() } else { 0.0 };
        let t = self.thumb;
        if self.upright {
            Rect::new(t.left - more, t.top, t.width() + more, t.height())
        } else {
            Rect::new(t.left, t.top - more, t.width(), t.height() + more)
        }
    }

    fn along(&self, at: Point) -> f32 {
        if self.upright { at.y } else { at.x }
    }

    /// Takes hold at `at`: how far into the thumb it is held. Beside the thumb, the thumb's
    /// middle is what comes to the pointer.
    pub fn hold(&self, at: Point) -> f32 {
        let (from, to) =
            if self.upright { (self.thumb.top, self.thumb.bottom) } else { (self.thumb.left, self.thumb.right) };
        let p = self.along(at);
        if (from..to).contains(&p) { p - from } else { (to - from) / 2.0 }
    }

    /// The offset with the thumb held `held` px in and the pointer at `at`.
    pub fn offset(&self, held: f32, at: Point) -> f32 {
        if self.room <= 0.0 {
            return 0.0;
        }
        (((self.along(at) - held - self.start) / self.room).clamp(0.0, 1.0) * self.max).round()
    }
}

/// What a pointer event meant to a scrollbar ([`Scroll::pointer`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Touch {
    /// Nothing: the event is the view's.
    None,
    /// The bar shows differently; the event is still the view's.
    Seen,
    /// The bar's own: the view must not see it, and redraws.
    Taken,
}

#[derive(Debug, Clone)]
/// Scroll.
pub struct Scroll {
    /// Where the content rests (device px from its top); the glide heads here.
    target: f32,
    /// A glide in progress: where it started, and when.
    glide: Option<(f32, Instant)>,
    /// Content and viewport heights as last drawn, device px.
    extent: Cell<(f32, f32)>,
    /// The last scroll, for the scrollbar's fade.
    active: Option<Instant>,
    /// The bar as last drawn.
    rail: Cell<Option<Rail>>,
    /// The pointer is over the bar.
    near: bool,
    /// How far into the thumb the pointer holds it.
    held: Option<f32>,
    spring: Spring,
    idle: Duration,
    fade: Duration,
}

impl Default for Scroll {
    fn default() -> Self {
        Self::new(&crate::theme::Theme::new(
            crate::theme::Style::Liquid,
            crate::theme::Scheme::Dark,
            crate::theme::SYSTEM_BLUE,
        )
        .motion)
    }
}

impl Scroll {
    /// Creates a new instance.
    pub fn new(motion: &MotionTokens) -> Self {
        Self {
            target: 0.0,
            glide: None,
            extent: Cell::new((0.0, 0.0)),
            active: None,
            rail: Cell::new(None),
            near: false,
            held: None,
            spring: motion.scroll,
            idle: Duration::from_secs_f32(motion.scrollbar_idle),
            fade: Duration::from_secs_f32(motion.scrollbar_fade),
        }
    }

    /// How far the content can move: content less viewport.
    pub fn max(&self) -> f32 {
        let (content, viewport) = self.extent.get();
        (content - viewport).max(0.0)
    }

    /// Records the content's and the viewport's heights (device px) as drawn.
    pub fn set_extent(&self, content: f32, viewport: f32) {
        self.extent.set((content, viewport));
    }

    /// Records where the bar lies as drawn (`Frame::scroll` and `Frame::scrollbar` do).
    pub fn set_rail(&self, rail: Option<Rail>) {
        self.rail.set(rail);
    }

    /// Whether the bar is under the pointer or held: it is drawn thicker, and stays.
    pub fn wide(&self) -> bool {
        self.near || self.held.is_some()
    }

    /// Offers a pointer event to the bar, before the view sees it.
    pub fn pointer(&mut self, event: &Event, now: Instant) -> Touch {
        let near = |this: &Self, at| this.rail.get().is_some_and(|r| r.near(at));
        match *event {
            Event::Press(p, Button::Left) | Event::DoubleClick(p, Button::Left) if near(self, p.at) => {
                let Some(rail) = self.rail.get() else { return Touch::None };
                let held = rail.hold(p.at);
                self.held = Some(held);
                self.near = true;
                self.set(rail.offset(held, p.at), now);
                Touch::Taken
            }
            Event::Move(p) => match (self.held, self.rail.get()) {
                (Some(held), Some(rail)) => {
                    self.set(rail.offset(held, p.at), now);
                    Touch::Taken
                }
                _ => self.approach(near(self, p.at), now),
            },
            Event::Release(p, Button::Left) if self.held.is_some() => {
                self.held = None;
                self.approach(near(self, p.at), now);
                Touch::Taken
            }
            Event::CaptureLost | Event::Cancelled | Event::Deactivated if self.held.take().is_some() => {
                self.approach(false, now);
                Touch::Seen
            }
            // Dragged on outside the window it is still held.
            Event::Leave if self.held.is_none() => self.approach(false, now),
            _ => Touch::None,
        }
    }

    fn approach(&mut self, near: bool, now: Instant) -> Touch {
        if self.near == near {
            return Touch::None;
        }
        self.near = near;
        self.active = Some(now);
        Touch::Seen
    }

    /// Rests at `offset`, at once.
    fn set(&mut self, offset: f32, now: Instant) {
        self.target = offset.clamp(0.0, self.max());
        self.glide = None;
        self.active = Some(now);
    }

    /// The offset to draw at `now` (whole pixels, so text stays crisp).
    pub fn offset(&self, now: Instant) -> f32 {
        let value = match self.glide {
            Some((from, start)) => {
                let t = now.saturating_duration_since(start).as_secs_f32();
                from + (self.target - from) * self.spring.at(t)
            }
            None => self.target,
        };
        value.clamp(0.0, self.max()).round()
    }

    /// The wheel moved by `delta` (positive is up, 120 a notch) at `s` device px per design
    /// px. Whether the offset changed.
    pub fn wheel(&mut self, delta: i16, s: f32, now: Instant) -> bool {
        let notch = delta % 120 == 0;
        let by = wheel_step(delta, s, self.extent.get().1);
        self.scroll_by(by, notch, now)
    }

    /// Moves by `by` device px, gliding or at once.
    pub fn scroll_by(&mut self, by: f32, glide: bool, now: Instant) -> bool {
        let from = self.offset(now);
        let target = (self.target + by).clamp(0.0, self.max());
        if target == self.target && (self.glide.is_none() || from == target) {
            self.glide = None;
            return false;
        }
        self.target = target;
        self.glide = glide.then_some((from, now));
        self.active = Some(now);
        true
    }

    /// Scrolls by a viewport less a little overlap (Page Up / Page Down).
    pub fn page(&mut self, down: bool, now: Instant) -> bool {
        let (_, viewport) = self.extent.get();
        let by = (viewport * PAGE).max(1.0);
        self.scroll_by(if down { by } else { -by }, true, now)
    }

    /// Scrolls just enough to show `top..bottom` (content px from its top), for keyboard
    /// focus.
    pub fn reveal(&mut self, top: f32, bottom: f32, now: Instant) -> bool {
        let (_, viewport) = self.extent.get();
        let at = self.target;
        if top < at {
            self.scroll_by(top - at, true, now)
        } else if bottom > at + viewport {
            self.scroll_by(bottom - at - viewport, true, now)
        } else {
            false
        }
    }

    /// Back to the top, at once (a reopened list).
    pub fn reset(&mut self) {
        self.target = 0.0;
        self.glide = None;
        self.active = None;
        self.held = None;
        self.near = false;
    }

    /// The scrollbar's opacity at `now`, 0..=1: shown while scrolling, then fading.
    pub fn bar(&self, now: Instant) -> f32 {
        if self.max() <= 0.0 {
            return 0.0;
        }
        if self.wide() {
            return 1.0;
        }
        let Some(active) = self.active else {
            return 0.0;
        };
        let since = now.saturating_duration_since(active);
        if since <= self.idle {
            1.0
        } else {
            let t = (since - self.idle).as_secs_f32() / self.fade.as_secs_f32().max(0.001);
            (1.0 - t).clamp(0.0, 1.0)
        }
    }

    /// Advances the glide and the fade: whether the view changed since `last` was drawn, and
    /// when to tick again (`None` once everything rests).
    pub fn tick(&mut self, now: Instant) -> (bool, Option<Instant>) {
        let mut moving = false;
        if let Some((_, start)) = self.glide {
            let t = now.saturating_duration_since(start).as_secs_f32();
            if t >= self.spring.settle(0.002) {
                self.glide = None;
            }
            moving = true;
        }
        let next = match self.active {
            _ if moving => Some(now + FRAME),
            // Under the pointer the bar stays; it fades from when the pointer leaves.
            _ if self.wide() => None,
            Some(active) => {
                let since = now.saturating_duration_since(active);
                if since < self.idle {
                    // Wake when the fade starts.
                    Some(active + self.idle)
                } else if since < self.idle + self.fade {
                    moving = true;
                    Some(now + FRAME)
                } else {
                    // The last frame of the fade (alpha 0) is drawn by this tick.
                    self.active = None;
                    moving = true;
                    None
                }
            }
            None => None,
        };
        (moving, next)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn touchpad_deltas_move_at_once_and_notches_glide_within_the_content() {
        let now = Instant::now();
        let mut scroll = Scroll::default();
        scroll.set_extent(1000.0, 300.0);
        assert!(scroll.wheel(-30, 1.0, now), "a touchpad delta");
        assert_eq!(scroll.offset(now), 25.0, "30/120 of a notch, at once");
        assert!(scroll.wheel(-120, 1.0, now));
        assert_eq!(scroll.offset(now), 25.0, "a notch starts where it was");
        let later = now + Duration::from_millis(600);
        assert_eq!(scroll.offset(later), 125.0, "and glides a notch down");
        for _ in 0..40 {
            scroll.wheel(-120, 1.0, later);
        }
        assert_eq!(scroll.offset(later + Duration::from_secs(2)), 700.0, "clamped");
        assert!(!scroll.wheel(-120, 1.0, later + Duration::from_secs(2)));
    }

    #[test]
    fn a_notch_goes_as_far_as_the_system_says_and_never_past_what_was_in_sight() {
        assert_eq!(step(-120, Some(3.0), 1.5, 900.0), 150.0);
        assert_eq!(step(120, Some(6.0), 1.0, 900.0), -200.0);
        assert_eq!(step(-120, Some(100.0), 1.0, 200.0), 170.0);
        assert_eq!(step(-240, None, 1.0, 200.0), 340.0, "two pages");
    }

    #[test]
    fn quick_notches_never_trail_far_behind_the_finger() {
        let start = Instant::now();
        let mut scroll = Scroll::default();
        scroll.set_extent(100_000.0, 1000.0);
        let mut now = start;
        for _ in 0..30 {
            scroll.wheel(-120, 1.0, now);
            now += Duration::from_millis(30);
        }
        let behind = 30.0 * NOTCH - scroll.offset(now);
        assert!(behind < 2.0 * NOTCH, "{behind} px behind");
    }

    #[test]
    fn the_bar_shows_under_the_pointer_follows_a_drag_and_jumps_to_a_press() {
        let at = |x: f32, y: f32| crate::Pointer { at: Point::new(x, y), screen: (0, 0) };
        let theme = Theme::new(crate::Style::Liquid, crate::Scheme::Dark, crate::theme::SYSTEM_BLUE);
        let view = Rect::new(0.0, 0.0, 200.0, 300.0);
        let now = Instant::now();
        let mut scroll = Scroll::default();
        let draw = |scroll: &Scroll| {
            scroll.set_extent(1200.0, 300.0);
            scroll.set_rail(Rail::new(&theme, view, true, 1200.0, scroll.offset(now), 1.0));
        };
        draw(&scroll);
        assert_eq!(scroll.pointer(&Event::Press(at(100.0, 20.0), Button::Left), now), Touch::None, "the view's own");
        assert_eq!(scroll.pointer(&Event::Move(at(195.0, 20.0)), now), Touch::Seen);
        assert_eq!((scroll.bar(now), scroll.tick(now)), (1.0, (false, None)), "shown, with nothing to do");
        assert_eq!(scroll.pointer(&Event::Press(at(195.0, 20.0), Button::Left), now), Touch::Taken);
        assert_eq!(scroll.offset(now), 0.0, "held where it is");
        draw(&scroll);
        assert_eq!(scroll.pointer(&Event::Move(at(60.0, 1000.0)), now), Touch::Taken, "also away from the bar");
        assert_eq!(scroll.offset(now), 900.0);
        draw(&scroll);
        assert_eq!(scroll.pointer(&Event::Release(at(60.0, 1000.0), Button::Left), now), Touch::Taken);
        assert!(!scroll.wide());
        assert_eq!(scroll.pointer(&Event::Press(at(195.0, 150.0), Button::Left), now), Touch::Taken);
        assert!((scroll.offset(now) - 450.0).abs() < 5.0, "the thumb's middle comes to the press");
        assert!(Rail::new(&theme, view, true, 300.0, 0.0, 1.0).is_none(), "content that fits has no bar");
    }

    #[test]
    fn the_scrollbar_shows_while_scrolling_then_fades_and_ticks_stop() {
        let now = Instant::now();
        let mut scroll = Scroll::default();
        scroll.set_extent(1000.0, 300.0);
        assert_eq!(scroll.bar(now), 0.0, "hidden until scrolled");
        assert_eq!(scroll.tick(now), (false, None), "nothing to do at rest");
        scroll.wheel(-40, 1.0, now);
        assert_eq!(scroll.bar(now), 1.0);
        let (_, next) = scroll.tick(now);
        assert_eq!(next, Some(now + scroll.idle), "sleeps until the fade");
        let fading = now + scroll.idle + scroll.fade / 2;
        assert!(scroll.bar(fading) > 0.0 && scroll.bar(fading) < 1.0);
        assert!(scroll.tick(fading).0);
        let done = now + scroll.idle + scroll.fade + Duration::from_millis(1);
        assert_eq!(scroll.tick(done), (true, None), "draws the faded frame, then rests");
        assert_eq!(scroll.tick(done), (false, None));
        let mut short = Scroll::default();
        short.set_extent(200.0, 300.0);
        assert!(!short.wheel(-120, 1.0, now), "content that fits never scrolls");
        assert_eq!(short.bar(now), 0.0);
    }
}
