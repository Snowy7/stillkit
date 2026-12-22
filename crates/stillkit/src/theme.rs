//! The design tokens every surface draws from: one [`Theme`] per style, scheme and accent.
//!
//! - **Colour roles** ([`Palette`]): labels in four steps, fills in three, separators, accent,
//!   destructive, the surface itself. Tuned for text **on glass**: the label steps sit above
//!   Apple's (whose vibrancy blend we can't use on a layered window), and every step is held to
//!   a contrast floor over its own surface by a test (label 7:1, the kit's AAA target from
//!   liquid-rust's large light glass; secondary 4.5:1; tertiary 3:1).
//! - **Type** ([`TypeRamp`], [`TextRole`]): Segoe UI Variable through its axes, so a 500
//!   weight is a real medium and the optical size follows the size, with tracking and line
//!   heights per role.
//! - **Space, radii, elevation, motion** ([`Metrics`], [`Radii`], [`Shadows`] per
//!   [`ShadowLevel`] in [`Elevation`]'s colour, [`MotionTokens`]). Radii are concentric: a card inside a panel is the panel's radius less
//!   the padding between them ([`Radii::concentric`]).
//! - **Glass**: the five styles are token sets over the same components. Liquid, One UI and
//!   Fluent put engine glass under a surface (one border total, drawn by the engine); Solid and
//!   Mono draw their own fill and, for Solid, one hairline.
//!
//! Values are in design pixels (96 DPI); the kit's [`crate::kit::Frame`] multiplies them by the
//! surface's scale. Adaptive light/dark for small glass and the springs follow liquid-rust
//! (github.com/al1h3n/liquid-rust, MIT/Apache-2.0), which matches Apple's iOS 26 kit.

#[cfg(feature = "serde")]
mod data;
mod parts;
pub use parts::*;

use std::sync::Arc;

use crate::geom::Rgba;
use crate::glass::GlassMaterial;
use crate::icons::IconSet;
use crate::motion::Spring;
use crate::text::{TextStyle, VARIABLE};

/// The five looks (plan, "Styles").
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Style {
    /// macOS Tahoe: clear Liquid Glass, capsule controls, vector icons.
    #[default]
    Liquid,
    /// One UI: tinted blur, large radii, bold titles.
    OneUi,
    /// Opaque surfaces with one crisp hairline.
    Solid,
    /// Windows 11: tinted blur, small radii, Segoe Fluent Icons.
    Fluent,
    /// Monochrome: no accent colour, a flat tint.
    Mono,
}

impl Style {
    /// All.
    pub const ALL: [Self; 5] = [
        Self::Liquid,
        Self::OneUi,
        Self::Solid,
        Self::Fluent,
        Self::Mono,
    ];

    /// Name.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Liquid => "liquid",
            Self::OneUi => "oneui",
            Self::Solid => "solid",
            Self::Fluent => "fluent",
            Self::Mono => "mono",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
/// Scheme.
pub enum Scheme {
    /// Light.
    Light,
    /// Dark.
    Dark,
}

/// Colour roles, straight alpha. "On glass" means over the surface's own material.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Palette {
    /// Neutral slider fills and glyphs use the label and surface.
    pub monochrome: bool,
    /// Titles, values, glyphs.
    pub label: Rgba,
    /// Subtitles, details.
    pub secondary: Rgba,
    /// Timestamps, placeholders, hints.
    pub tertiary: Rgba,
    /// Disabled text and glyphs.
    pub quaternary: Rgba,
    /// A control's resting fill: an off switch, a slider's track, a plain button.
    pub fill: Rgba,
    /// Cards, tiles and grouped rows on the surface.
    pub card: Rgba,
    /// A quieter well (a text field, a segmented control's track).
    pub well: Rgba,
    /// Separator.
    pub separator: Rgba,
    /// Accent.
    pub accent: Rgba,
    /// Text and glyphs on an accent fill.
    pub on_accent: Rgba,
    /// The accent as a wash (tinted buttons, a selected row).
    pub accent_wash: Rgba,
    /// Destructive.
    pub destructive: Rgba,
    /// Success.
    pub success: Rgba,
    /// Warning.
    pub warning: Rgba,
    /// The surface's own fill where there is no glass (and the glass's tint).
    pub surface: Rgba,
    /// Popovers and tooltips drawn by the shell over the surface.
    pub elevated: Rgba,
    /// Washes over a hovered and a pressed control.
    pub hover: Rgba,
    /// Pressed.
    pub pressed: Rgba,
    /// A switch's or slider's knob.
    pub knob: Rgba,
    /// The overlay scrollbar's thumb.
    pub scrollbar: Rgba,
    /// Shadow.
    pub shadow: Rgba,
}

/// A step of the type ramp.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TextRole {
    /// Hero values (a clock, a temperature in a large widget).
    LargeTitle,
    /// Title1.
    Title1,
    /// Panel titles.
    Title2,
    /// Widget and section titles.
    Title3,
    /// Row and card titles.
    Headline,
    /// Reading text.
    Body,
    /// Secondary lines under a title.
    Callout,
    /// Section headers, small labels.
    Subheadline,
    /// Timestamps, footers.
    Footnote,
    /// Badges, counts, axis labels.
    Caption,
}

impl TextRole {
    /// All.
    pub const ALL: [Self; 10] = [
        Self::LargeTitle,
        Self::Title1,
        Self::Title2,
        Self::Title3,
        Self::Headline,
        Self::Body,
        Self::Callout,
        Self::Subheadline,
        Self::Footnote,
        Self::Caption,
    ];
}

/// One role's type, design px.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Font {
    /// Size.
    pub size: f32,
    /// Weight.
    pub weight: u16,
    /// Extra space per character (negative tightens).
    pub tracking: f32,
    /// Baseline-to-baseline distance of wrapped lines.
    pub line: f32,
}

#[derive(Debug, Clone, PartialEq)]
/// Type ramp.
pub struct TypeRamp {
    /// Family.
    pub family: Arc<str>,
    /// Roles.
    pub roles: [Font; 10],
}

impl TypeRamp {
    /// Font.
    pub fn font(&self, role: TextRole) -> Font {
        self.roles[role as usize]
    }

    /// `role` at `s` device px per design px.
    pub fn style(&self, role: TextRole, s: f32) -> TextStyle {
        let f = self.font(role);
        TextStyle {
            family: self.family.clone(),
            size: f.size * s,
            weight: f.weight,
            tracking: f.tracking * s,
            optical: f.size * 0.75,
        }
    }

    /// The line height of `role` in device px.
    pub fn line(&self, role: TextRole, s: f32) -> f32 {
        (self.font(role).line * s).round()
    }
}

/// Lengths, design px.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Metrics {
    /// Inside a panel's edge.
    pub pad: f32,
    /// Between blocks of a panel.
    pub gap: f32,
    /// Between items of a list or a row of controls.
    pub item: f32,
    /// A row with a title and a subtitle.
    pub row: f32,
    /// A row with a title only.
    pub row_single: f32,
    /// A button's height.
    pub control: f32,
    /// Control small.
    pub control_small: f32,
    /// A row's or a button's glyph.
    pub icon: f32,
    /// Icon small.
    pub icon_small: f32,
    /// Icon large.
    pub icon_large: f32,
    /// Smallest pointer target.
    pub hit: f32,
    /// The overlay scrollbar's thickness and its inset from the viewport's edge.
    pub scrollbar: f32,
    /// Scrollbar inset.
    pub scrollbar_inset: f32,
}

/// Corner radii, design px.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Radii {
    /// A panel, flyout, menu or widget body.
    pub surface: f32,
    /// A card inside a surface: concentric with it across `Metrics::pad`.
    pub card: f32,
    /// Buttons, fields and rows' highlights; `None` makes them capsules.
    pub control: Option<f32>,
    /// Badges, thumbnails.
    pub small: f32,
}

impl Radii {
    /// The radius of a shape inset `inset` inside one of radius `outer`: concentric corners
    /// share their centre, so the inner radius is the outer less the inset (never below
    /// `min`).
    pub fn concentric(outer: f32, inset: f32, min: f32) -> f32 {
        (outer - inset).max(min)
    }
}

/// The stepped shadow under shell-drawn popovers ([`crate::Op::Shadow`]; glass surfaces get
/// theirs from the engine), and the colour every [`ShadowLevel`] is drawn in: a transparent
/// `color` turns all of a theme's shadows off.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Elevation {
    /// Spread.
    pub spread: f32,
    /// Drop.
    pub drop: f32,
    /// Color.
    pub color: Rgba,
}

/// How high a surface floats, from a card on its panel to a dialog: which of the look's
/// [`Shadows`] it casts ([`Theme::shadow`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ShadowLevel {
    /// A card or tile on its surface.
    Card,
    /// Something lifted off its surface (a dragged item, a floating button); el's `.shadow()`.
    #[default]
    Raised,
    /// Menus, selects, tooltips and command palettes.
    Menu,
    /// Popovers anchored to their trigger.
    Popover,
    /// Dialogs and sheets over the window.
    Dialog,
    /// Toasts and notifications.
    Toast,
}

/// One soft shadow, CSS `box-shadow` style (outset): the box grown by `spread`, moved by
/// `offset`, filled with `color` and blurred by `blur` (σ = `blur / 2`). Design px in a theme
/// and in el, device px in [`crate::Op::SoftShadow`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SoftShadow {
    /// Blur.
    pub blur: f32,
    /// Offset.
    pub offset: (f32, f32),
    /// Spread.
    pub spread: f32,
    /// Color.
    pub color: Rgba,
}

/// One layer of a [`ShadowLevel`], design px: straight down by `y`. Its colour is the theme's
/// [`Elevation::color`] with `strength` times its alpha (which is 0.18 in light schemes and
/// 0.45 in dark ones), so one colour tunes, and one switch clears, every level.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ShadowLayer {
    /// Blur.
    pub blur: f32,
    /// Vertical coordinate.
    pub y: f32,
    /// Spread.
    pub spread: f32,
    /// Strength.
    pub strength: f32,
}

impl ShadowLayer {
    /// No shadow (the second layer of a one-layer level).
    pub const NONE: Self = Self { blur: 0.0, y: 0.0, spread: 0.0, strength: 0.0 };

    /// Creates a new instance.
    pub const fn new(blur: f32, y: f32, spread: f32, strength: f32) -> Self {
        Self { blur, y, spread, strength }
    }
}

/// A look's elevation: per level a tight key shadow (the contact edge) and a wide ambient one
/// (the lift), the way Apple's and Fluent's menus are built. A theme part, mixed like the others
/// ([`Theme::shadows`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shadows {
    /// Card.
    pub card: [ShadowLayer; 2],
    /// Raised.
    pub raised: [ShadowLayer; 2],
    /// Menu.
    pub menu: [ShadowLayer; 2],
    /// Popover.
    pub popover: [ShadowLayer; 2],
    /// Dialog.
    pub dialog: [ShadowLayer; 2],
    /// Toast.
    pub toast: [ShadowLayer; 2],
}

impl Shadows {
    /// Level.
    pub fn level(&self, level: ShadowLevel) -> &[ShadowLayer; 2] {
        match level {
            ShadowLevel::Card => &self.card,
            ShadowLevel::Raised => &self.raised,
            ShadowLevel::Menu => &self.menu,
            ShadowLevel::Popover => &self.popover,
            ShadowLevel::Dialog => &self.dialog,
            ShadowLevel::Toast => &self.toast,
        }
    }
}

/// Motion tokens, Apple's duration/bounce springs (see [`Spring::apple`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MotionTokens {
    /// Press and release, drags.
    pub interactive: Spring,
    /// Panels opening.
    pub open: Spring,
    /// Layout changes, a switch's knob.
    pub layout: Spring,
    /// A wheel notch scrolling.
    pub scroll: Spring,
    /// How long the scrollbar stays after the last scroll, then fades, in seconds.
    pub scrollbar_idle: f32,
    /// Scrollbar fade.
    pub scrollbar_fade: f32,
}

/// Every token a surface draws with.
#[derive(Debug, Clone, PartialEq)]
pub struct Theme {
    /// Composable surface optics.
    pub material: Material,
    /// Focus-ring geometry and ink opacity, in design pixels.
    pub focus_ring: FocusRing,
    /// Monochrome slider fills use label and surface ink.
    pub monochrome: bool,
    card_min: f32,
    mixed: bool,
    palettes: [Palette; 2],
    /// Style.
    pub style: Style,
    /// Scheme.
    pub scheme: Scheme,
    /// Color.
    pub color: Palette,
    /// Font.
    pub font: TypeRamp,
    /// Metrics.
    pub metrics: Metrics,
    /// Radius.
    pub radius: Radii,
    /// Elevation.
    pub elevation: Elevation,
    /// The soft shadows of each [`ShadowLevel`], drawn in `elevation.color`.
    pub shadows: Shadows,
    /// Motion.
    pub motion: MotionTokens,
    /// Icons.
    pub icons: IconSet,
    /// Icon stroke per 24 units of icon size (Lucide draws 2; SF-like is lighter).
    pub icon_weight: f32,
    /// Engine glass under surfaces, or `None` for a drawn [`Palette::surface`].
    pub glass: Option<GlassMaterial>,
    /// A surface hairline. The kit draws it on glassless bodies; hosts with an explicit edge
    /// control can also draw it over glass, independently of the material's specular rim.
    pub border: Option<Rgba>,
}

/// iOS 26 `systemBlue` (`#0088FF`, liquid-rust's `Color::BLUE`): the accent when Windows gives
/// none.
pub const SYSTEM_BLUE: Rgba = Rgba::new(0.0, 136.0 / 255.0, 1.0, 1.0);

impl Theme {
    /// A surface override and its concentric cards, without changing the style's defaults.
    pub fn with_surface_radius(mut self, radius: f32) -> Self {
        self.radius.surface = radius.max(0.0);
        self.update_card_radius();
        self
    }

    fn update_card_radius(&mut self) {
        // A small rounded panel still has rounded cards. Only an explicitly
        // square surface should flatten a theme's nonzero minimum radius.
        let outer = self.radius.surface;
        self.radius.card = Radii::concentric(outer, self.metrics.pad, self.card_min.min(outer));
    }

    /// Compatibility adapter; prefer [`Theme::liquid`] and the part builders.
    /// `style` in `scheme`, with `accent` (Windows' accent colour, or [`SYSTEM_BLUE`]).
    pub fn new(style: Style, scheme: Scheme, accent: Rgba) -> Self {
        match style {
            Style::Liquid => Self::liquid(scheme, accent),
            Style::OneUi => Self::one_ui(scheme, accent),
            Style::Solid => Self::solid(scheme, accent),
            Style::Fluent => Self::fluent(scheme, accent),
            Style::Mono => Self::mono(scheme, accent),
        }
    }

    /// Dark.
    pub fn dark(&self) -> bool {
        self.scheme == Scheme::Dark
    }

    /// The soft shadows `level` casts, design px, in this theme's shadow colour (layers of no
    /// strength come out transparent).
    pub fn shadow(&self, level: ShadowLevel) -> [SoftShadow; 2] {
        let base = self.elevation.color;
        self.shadows.level(level).map(|l| SoftShadow {
            blur: l.blur,
            offset: (0.0, l.y),
            spread: l.spread,
            color: base.with_alpha((base.a * l.strength).min(1.0)),
        })
    }

    /// The scheme of content on glass whose smaller side is `min_side` design px, over a
    /// backdrop of WCAG luminance `backdrop` (when the engine reports one). liquid-rust's rule,
    /// from Apple's kit: small glass (buttons, a bar, a small widget) flips with what is behind
    /// it; from about 180 pt (panels, menus) it follows the colour scheme. It always takes one
    /// face or the other. The flip is where black and white text have equal contrast (0.179).
    pub fn adaptive(&self, min_side: f32, backdrop: Option<f32>) -> Scheme {
        let thickness = smoothstep(44.0, 320.0, min_side);
        let adapt = 1.0 - smoothstep(0.0, 0.5, thickness);
        match backdrop {
            Some(luminance) if adapt >= 0.5 => {
                if luminance > 0.179 {
                    Scheme::Light
                } else {
                    Scheme::Dark
                }
            }
            _ => self.scheme,
        }
    }

    /// This theme in `scheme` (for small glass that flipped, [`Theme::adaptive`]).
    pub fn with_scheme(&self, scheme: Scheme) -> Self {
        if scheme == self.scheme {
            return self.clone();
        }
        if !self.mixed {
            return Self::new(self.style, scheme, self.color.accent);
        }
        let mut theme = self.clone();
        theme.scheme = scheme;
        theme.recompute();
        theme
    }

    /// Keeps the accent and what is drawn on it readable over an opaque `surface` that isn't the
    /// theme's own, such as a colour the person chose.
    pub fn accent_on(&mut self, surface: Rgba) {
        let c = &mut self.color;
        c.accent = readable_accent(c.accent, surface);
        c.on_accent = on(c.accent);
        c.accent_wash = c.accent.with_alpha(c.accent_wash.a);
    }

    /// The menu component's tokens (`crate::Menu`), from this theme.
    pub fn tokens(&self) -> crate::Tokens {
        let base = crate::Tokens::default();
        crate::Tokens {
            font: self.font.style(TextRole::Body, 1.0),
            icons: crate::icons::SYSTEM_FAMILY.into(),
            colors: crate::Colors {
                text: self.color.label,
                text_dim: self.color.quaternary,
                hover: self.color.hover.with_alpha(self.color.hover.a * 1.6),
                line: self.color.separator,
                shadow: self.color.shadow.with_alpha(0.05),
            },
            material: crate::Material {
                tint: self.color.surface,
            },
            radius: crate::tokens::WINDOW_CORNER_RADIUS,
            border: self.border.is_some(),
            glass: self.glass,
            ..base
        }
    }

    /// The four label steps as the older [`crate::Ink`].
    pub fn ink(&self) -> crate::Ink {
        crate::Ink {
            primary: self.color.label,
            secondary: self.color.secondary,
            tertiary: self.color.tertiary,
            disabled: self.color.quaternary,
        }
    }
}

/// The engine material of `style` under a surface tinted `tint` (its alpha is the tint's
/// strength), or `None` for the styles that draw their own fill. The one place a style becomes
/// glass; bars, widgets, flyouts and menus all start here and only layer the user's knobs over
/// it.
///
/// - **Liquid**: Liquid Glass, a lens at the rim and a specular light (liquid-rust's regular).
/// - **One UI**: a frosted card, slightly translucent: heavy blur, no lens, no rim light.
/// - **Fluent**: Windows 11 acrylic: the heaviest blur under a strong tint, no lens or rim
///   (the engine drops dispersion and the inner rims with refraction and highlight at 0).
/// - **Solid**, **Mono**: no glass (opaque, and flat near-opaque monochrome).
pub fn material(style: Style, tint: Rgba) -> Option<GlassMaterial> {
    let preset = match style {
        Style::Liquid => Material::liquid(),
        Style::OneUi => Material::one_ui(),
        Style::Fluent => Material::fluent(),
        Style::Solid => Material::solid(),
        Style::Mono => Material::mono(),
    };
    let tint = tint.with_alpha(match style {
        Style::OneUi => tint.a.max(0.35),
        Style::Fluent => tint.a.max(0.6),
        _ => tint.a,
    });
    preset.resolve(tint).1
}

/// Whether `style` puts a lens under its surfaces (only Liquid; the others are flat).
pub const fn lensed(style: Style) -> bool {
    matches!(style, Style::Liquid)
}

/// The user's material controls (`config.json` › `look.material`, Studio's Look sliders). Each
/// one that is set replaces a surface's own value ([`GlassMaterial::tuned`]); unset ones keep it.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Knobs {
    /// Clear (1) to tinted (0).
    pub clarity: Option<f32>,
    /// Frost in design px (DIPs): 0 is no frost at all.
    pub blur: Option<f32>,
    /// Refraction.
    pub refraction: Option<f32>,
    /// Highlight.
    pub highlight: Option<f32>,
}

impl Knobs {
    /// `self` over `base`: each control set here wins.
    pub fn over(self, base: Knobs) -> Knobs {
        Knobs {
            clarity: self.clarity.or(base.clarity),
            blur: self.blur.or(base.blur),
            refraction: self.refraction.or(base.refraction),
            highlight: self.highlight.or(base.highlight),
        }
    }
}

impl GlassMaterial {
    /// Compatibility adapter. New code uses [`Material::overrides`].
    /// This surface material (its style's, from [`material`], with the surface's own defaults)
    /// under the user's `knobs`: the one rule bars, widgets, flyouts and menus all follow, so the
    /// same sliders give the same glass everywhere. Nothing is floored or capped: blur 0 is no
    /// frost, and clarity 1 is clear glass with no tint left (nearly invisible). A clarity the
    /// user set also sets the tint's strength, `1 - clarity`, on every surface alike; unset, each
    /// surface keeps its own. Refraction and the highlight belong to Liquid; the flat styles keep
    /// them at 0.
    pub fn tuned(self, style: Style, knobs: &Knobs) -> Self {
        Material::Glass {
            clarity: self.clarity,
            blur: self.blur,
            refraction: self.refraction,
            highlight: self.highlight,
            tint: Some(self.tint),
            tint_alpha: None,
            lensed: lensed(style),
        }
        .overrides(knobs)
        .resolve(self.tint)
        .1
        .expect("glass material stays glass")
    }
}

/// The user's style for surfaces that carry no look of their own (widgets), process-wide.
static ACTIVE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// Sets the user's active style (the shell sets it from `config.json` › `look`).
pub fn set_active(style: Style) {
    let index = Style::ALL.iter().position(|s| *s == style).unwrap_or(0);
    ACTIVE.store(index as u8, std::sync::atomic::Ordering::Relaxed);
}

/// The user's active style; Liquid until [`set_active`] says otherwise.
pub fn active() -> Style {
    Style::ALL[ACTIVE.load(std::sync::atomic::Ordering::Relaxed) as usize % Style::ALL.len()]
}

fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn hex(rgb: u32, a: f32) -> Rgba {
    Rgba::rgb8([(rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8], a)
}

/// WCAG relative luminance of an opaque sRGB colour.
pub fn luminance(c: Rgba) -> f32 {
    let lin = |v: f32| {
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * lin(c.r) + 0.7152 * lin(c.g) + 0.0722 * lin(c.b)
}

/// WCAG contrast ratio of two opaque colours.
pub fn contrast(a: Rgba, b: Rgba) -> f32 {
    let (la, lb) = (luminance(a), luminance(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

/// `top` composited over opaque `under` (straight alpha, in sRGB as DWM blends).
pub fn over(top: Rgba, under: Rgba) -> Rgba {
    let mix = |a: f32, b: f32| a * top.a + b * (1.0 - top.a);
    Rgba::new(
        mix(top.r, under.r),
        mix(top.g, under.g),
        mix(top.b, under.b),
        1.0,
    )
}

fn mix(a: Rgba, b: Rgba, t: f32) -> Rgba {
    Rgba::new(
        a.r + (b.r - a.r) * t,
        a.g + (b.g - a.g) * t,
        a.b + (b.b - a.b) * t,
        a.a + (b.a - a.a) * t,
    )
}

fn palette(spec: &PalettePreset, dark: bool, accent: Rgba) -> Palette {
    // Labels: Apple's (white / `#3C3C43` on light) with the lower steps raised for glass.
    let (ink, sub) = if dark {
        (hex(0xFFFFFF, 1.0), hex(0xEBEBF5, 1.0))
    } else {
        (hex(0x000000, 0.88), hex(0x3C3C43, 1.0))
    };
    let index = usize::from(dark);
    let (secondary, tertiary, quaternary) = spec.steps[index];
    let (rgb, alpha) = spec.surface[index];
    let surface = hex(rgb, alpha);
    let wash = |a: f32| {
        if dark {
            ink.with_alpha(a)
        } else {
            hex(0x000000, a)
        }
    };
    let (rgb, alpha) = spec.card[index];
    let card = hex(rgb, alpha);
    // Mono has no colour: its accent is the label.
    let accent = if spec.monochrome {
        if dark {
            hex(0xF2F2F2, 1.0)
        } else {
            hex(0x1C1C1E, 1.0)
        }
    } else {
        readable_accent(
            accent,
            over(
                surface,
                if dark {
                    hex(0, 1.0)
                } else {
                    hex(0xFFFFFF, 1.0)
                },
            ),
        )
    };
    let on_accent = on(accent);
    Palette {
        monochrome: spec.monochrome,
        label: ink,
        secondary: sub.with_alpha(secondary),
        tertiary: sub.with_alpha(tertiary),
        quaternary: sub.with_alpha(quaternary),
        fill: if dark {
            hex(0xFFFFFF, 0.16)
        } else {
            hex(0x787880, 0.20)
        },
        card,
        well: if dark {
            hex(0xFFFFFF, 0.07)
        } else {
            hex(0x787880, 0.10)
        },
        separator: if dark {
            hex(0xFFFFFF, 0.13)
        } else {
            hex(0x3C3C43, 0.16)
        },
        accent,
        on_accent,
        accent_wash: accent.with_alpha(if dark { 0.24 } else { 0.16 }),
        destructive: if dark {
            hex(0xFF453A, 1.0)
        } else {
            hex(0xFF3B30, 1.0)
        },
        success: if dark {
            hex(0x30D158, 1.0)
        } else {
            hex(0x34C759, 1.0)
        },
        warning: if dark {
            hex(0xFF9F0A, 1.0)
        } else {
            hex(0xFF9500, 1.0)
        },
        surface,
        elevated: if dark {
            hex(0x2C2C2E, 0.98)
        } else {
            hex(0xFFFFFF, 0.98)
        },
        hover: wash(if dark { 0.08 } else { 0.05 }),
        pressed: wash(if dark { 0.16 } else { 0.10 }),
        knob: hex(0xFFFFFF, 1.0),
        scrollbar: wash(if dark { 0.42 } else { 0.36 }),
        shadow: hex(0x000000, if dark { 0.45 } else { 0.18 }),
    }
}

/// White or near-black, for text and glyphs on `accent`.
pub fn on(accent: Rgba) -> Rgba {
    if contrast(hex(0xFFFFFF, 1.0), accent) >= 3.0 {
        hex(0xFFFFFF, 1.0)
    } else {
        hex(0x111113, 1.0)
    }
}

/// `accent`, lightened (on dark) or darkened (on light) until it reaches 3:1 against
/// `surface`, so an accent glyph or a selected switch reads on either scheme.
pub fn readable_accent(accent: Rgba, surface: Rgba) -> Rgba {
    let toward = if luminance(surface) < 0.18 {
        hex(0xFFFFFF, 1.0)
    } else {
        hex(0x000000, 1.0)
    };
    let mut c = accent.with_alpha(1.0);
    for _ in 0..24 {
        if contrast(c, surface) >= 3.0 {
            break;
        }
        c = mix(c, toward, 0.12);
    }
    c
}

fn ramp_fluent() -> TypeRamp {
    let f = |size, weight, tracking, line| Font {
        size,
        weight,
        tracking,
        line,
    };
    TypeRamp {
        family: VARIABLE.into(),
        roles: [
            f(28.0, 600, -0.3, 36.0),
            f(20.0, 600, -0.2, 26.0),
            f(16.0, 600, 0.0, 22.0),
            f(14.0, 600, 0.0, 20.0),
            f(14.0, 600, 0.0, 20.0),
            f(14.0, 400, 0.0, 20.0),
            f(13.0, 400, 0.0, 18.0),
            f(12.0, 600, 0.0, 16.0),
            f(12.0, 400, 0.0, 16.0),
            f(11.0, 400, 0.0, 14.0),
        ],
    }
}
fn ramp_one_ui() -> TypeRamp {
    let f = |size, weight, tracking, line| Font {
        size,
        weight,
        tracking,
        line,
    };
    TypeRamp {
        family: VARIABLE.into(),
        roles: [
            f(30.0, 700, -0.5, 36.0),
            f(23.0, 700, -0.3, 28.0),
            f(18.0, 700, -0.2, 23.0),
            f(16.0, 700, -0.1, 21.0),
            f(15.0, 600, 0.0, 20.0),
            f(15.0, 400, 0.0, 20.0),
            f(13.0, 400, 0.0, 18.0),
            f(12.0, 600, 0.0, 16.0),
            f(12.0, 400, 0.0, 16.0),
            f(11.0, 600, 0.0, 14.0),
        ],
    }
}
fn ramp_liquid() -> TypeRamp {
    let f = |size, weight, tracking, line| Font {
        size,
        weight,
        tracking,
        line,
    };
    TypeRamp {
        family: VARIABLE.into(),
        roles: [
            f(28.0, 700, -0.6, 34.0),
            f(22.0, 700, -0.4, 28.0),
            f(17.0, 600, -0.2, 22.0),
            f(15.0, 600, -0.1, 20.0),
            f(14.0, 600, 0.0, 19.0),
            f(14.0, 400, 0.0, 19.0),
            f(13.0, 400, 0.0, 17.0),
            f(12.0, 600, 0.1, 16.0),
            f(12.0, 400, 0.0, 16.0),
            f(11.0, 500, 0.1, 14.0),
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_keep_their_contrast_floors_over_their_own_surface_in_every_style() {
        for style in Style::ALL {
            for scheme in [Scheme::Dark, Scheme::Light] {
                let t = Theme::new(style, scheme, SYSTEM_BLUE);
                let under = if t.dark() {
                    hex(0x000000, 1.0)
                } else {
                    hex(0xFFFFFF, 1.0)
                };
                // The worst case for the surface: its tint over a backdrop of the other
                // extreme is checked by the engine's glass; here, over its own scheme's.
                let surface = over(t.color.surface, under);
                let check = |name: &str, c: Rgba, floor: f32| {
                    let ratio = contrast(over(c, surface), surface);
                    assert!(
                        ratio >= floor,
                        "{style:?} {scheme:?} {name}: {ratio:.2}:1 < {floor}"
                    );
                };
                check("label", t.color.label, 7.0);
                check("secondary", t.color.secondary, 4.5);
                check("tertiary", t.color.tertiary, 3.0);
                // A card's labels too.
                let card = over(t.color.card, surface);
                let ratio = contrast(over(t.color.secondary, card), card);
                assert!(
                    ratio >= 4.5,
                    "{style:?} {scheme:?} secondary on card: {ratio:.2}"
                );
                if style != Style::Mono {
                    let a = contrast(t.color.accent, surface);
                    assert!(a >= 3.0, "{style:?} {scheme:?} accent {a:.2}");
                }
                let on = contrast(t.color.on_accent, t.color.accent);
                assert!(on >= 3.0, "{style:?} {scheme:?} on accent {on:.2}");
            }
        }
    }

    #[test]
    fn surface_overrides_preserve_the_card_minimum_across_shape_changes() {
        let liquid = Theme::liquid(Scheme::Dark, SYSTEM_BLUE);
        let small = liquid.clone().with_surface_radius(8.0);
        assert_eq!(small.radius.card, 8.0);
        let square = small.with_surface_radius(0.0);
        assert_eq!(square.radius.card, 0.0);
        let restored = square.with_surface_radius(liquid.radius.surface);
        assert_eq!(restored.radius.card, liquid.radius.card);
    }

    #[test]
    fn radii_are_concentric_and_glass_draws_no_border() {
        for style in Style::ALL {
            let t = Theme::new(style, Scheme::Dark, SYSTEM_BLUE);
            assert!(t.radius.card <= t.radius.surface);
            if t.glass.is_some() {
                assert_eq!(t.border, None, "{style:?}: one border, the engine's");
            }
        }
        assert_eq!(Radii::concentric(24.0, 12.0, 4.0), 12.0);
        assert_eq!(Radii::concentric(8.0, 8.0, 4.0), 4.0);
    }

    #[test]
    fn small_glass_flips_with_its_backdrop_and_panels_follow_the_scheme() {
        let t = Theme::new(Style::Liquid, Scheme::Dark, SYSTEM_BLUE);
        assert_eq!(
            t.adaptive(44.0, Some(0.8)),
            Scheme::Light,
            "a button over snow"
        );
        assert_eq!(t.adaptive(44.0, Some(0.02)), Scheme::Dark);
        assert_eq!(t.adaptive(380.0, Some(0.8)), Scheme::Dark, "a flyout");
        assert_eq!(t.adaptive(44.0, None), Scheme::Dark, "no backdrop known");
    }

    /// The user's controls reach the glass unclamped in every glass style: blur 0 is no frost,
    /// clarity 1 has no tint left, and the surface's own default is left exactly as it was.
    #[test]
    fn knobs_drive_every_glass_style_to_both_ends() {
        let tint = hex(0x17171A, 0.46);
        for style in [Style::Liquid, Style::OneUi, Style::Fluent] {
            let base = material(style, tint).unwrap();
            assert_eq!(
                base.tuned(style, &Knobs::default()),
                base,
                "{style:?}: unset keeps it"
            );
            let clear = base.tuned(
                style,
                &Knobs {
                    clarity: Some(1.0),
                    blur: Some(0.0),
                    ..Default::default()
                },
            );
            assert_eq!(
                (clear.clarity, clear.blur, clear.tint.a),
                (1.0, 0.0, 0.0),
                "{style:?}"
            );
            let tinted = base.tuned(
                style,
                &Knobs {
                    clarity: Some(0.0),
                    blur: Some(32.0),
                    ..Default::default()
                },
            );
            assert_eq!((tinted.clarity, tinted.blur), (0.0, 32.0), "{style:?}");
            assert!(
                tinted.tint.a > base.tint.a,
                "{style:?}: more tinted than its default"
            );
            let lens = base.tuned(
                style,
                &Knobs {
                    refraction: Some(1.0),
                    highlight: Some(1.0),
                    ..Default::default()
                },
            );
            assert_eq!(
                lens.refraction > 0.0,
                lensed(style),
                "{style:?}: only Liquid bends"
            );
        }
    }

    #[test]
    fn apple_springs_match_liquid_rust() {
        // ω₀ = 2π/0.5, ζ = 0.85 for .snappy.
        let s = Spring::SNAPPY;
        let w0 = std::f32::consts::TAU / 0.5;
        assert!((s.stiffness - w0 * w0).abs() < 0.01);
        assert!((s.damping - 2.0 * 0.85 * w0).abs() < 0.01);
        assert!(
            Spring::SMOOTH.at(0.5) > 0.98,
            "settles in about its duration"
        );
    }
}
