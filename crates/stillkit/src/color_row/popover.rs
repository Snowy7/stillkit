//! The parts of a color picker: a shade area and a hue strip. The owner places them, routes
//! pointer and key input and provides the text field; this owns the color model, the painting
//! and the accessible targets.
use std::sync::{Arc, OnceLock};

use crate::controls::{Behavior, Builder, Key, key};
use crate::{Image, Op, Point, Rect, Rgba, Role, Semantics};

#[derive(Debug, Clone, Copy, PartialEq)]
/// Hsv.
pub struct Hsv {
    /// Hue.
    pub hue: f32,
    /// Saturation.
    pub saturation: f32,
    /// Current value.
    pub value: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
/// Part.
pub enum Part {
    /// Saturation value.
    SaturationValue,
    /// Hue.
    Hue,
}

impl Hsv {
    /// From rgb.
    pub fn from_rgb(rgb: [u8; 3]) -> Self {
        let [r, g, b] = rgb.map(|channel| channel as f32 / 255.0);
        let max = r.max(g).max(b);
        let min = r.min(g).min(b);
        let delta = max - min;
        let hue = if delta <= f32::EPSILON {
            0.0
        } else if max == r {
            ((g - b) / delta).rem_euclid(6.0) * 60.0
        } else if max == g {
            ((b - r) / delta + 2.0) * 60.0
        } else {
            ((r - g) / delta + 4.0) * 60.0
        };
        Self {
            hue,
            saturation: if max == 0.0 { 0.0 } else { delta / max },
            value: max,
        }
    }

    /// Rgb.
    pub fn rgb(self) -> [u8; 3] {
        let hue = self.hue.rem_euclid(360.0) / 60.0;
        let chroma = self.value * self.saturation;
        let x = chroma * (1.0 - (hue % 2.0 - 1.0).abs());
        let rgb = match hue as u8 {
            0 => [chroma, x, 0.0],
            1 => [x, chroma, 0.0],
            2 => [0.0, chroma, x],
            3 => [0.0, x, chroma],
            4 => [x, 0.0, chroma],
            _ => [chroma, 0.0, x],
        };
        let m = self.value - chroma;
        rgb.map(|channel| ((channel + m) * 255.0).round().clamp(0.0, 255.0) as u8)
    }

    /// Position in device pixels.
    pub fn at(self, part: Part, rect: Rect, point: Point) -> Self {
        let x = ((point.x - rect.left) / rect.width().max(1.0)).clamp(0.0, 1.0);
        match part {
            Part::Hue => Self {
                hue: x * 359.999,
                ..self
            },
            Part::SaturationValue => Self {
                saturation: x,
                value: 1.0 - ((point.y - rect.top) / rect.height().max(1.0)).clamp(0.0, 1.0),
                ..self
            },
        }
    }
}

fn gradient(width: u32, height: u32, color: impl Fn(u32, u32) -> [u8; 3]) -> Arc<Image> {
    let mut pixels = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        for x in 0..width {
            let [r, g, b] = color(x, y);
            pixels.extend_from_slice(&[b, g, r, 255]);
        }
    }
    Arc::new(Image {
        width,
        height,
        pixels,
    })
}

/// The knob on a color area: a white ring around the color it stands on, with a dark hairline
/// so it shows on any color.
fn knob<A: Clone>(b: &mut Builder<'_, A>, at: Point, size: f32, color: [u8; 3]) {
    let rect = Rect::new(at.x - size / 2.0, at.y - size / 2.0, size, size);
    b.fill(rect.inflate(b.px(1.0)), size / 2.0 + b.px(1.0), Rgba::new(0.0, 0.0, 0.0, 0.35));
    b.fill(rect, size / 2.0, Rgba::new(1.0, 1.0, 1.0, 1.0));
    let inner = rect.inflate(-b.px(2.5));
    b.fill(inner, inner.height() / 2.0, Rgba::rgb8(color, 1.0));
}

/// The saturation (across) and brightness (up) of `color`'s hue. `action` receives drags.
pub fn shade<A: Clone>(b: &mut Builder<'_, A>, id: Key, rect: Rect, color: Hsv, action: A) {
    let image = gradient(96, 64, |x, y| {
        Hsv {
            hue: color.hue,
            saturation: x as f32 / 95.0,
            value: 1.0 - y as f32 / 63.0,
        }
        .rgb()
    });
    let radius = b.px(8.0);
    b.list.ops.push(Op::RoundedImage {
        rect,
        image,
        opacity: 1.0,
        source: None,
        radius,
    });
    // The knob stays whole inside the area at its edges.
    let size = b.px(16.0);
    let reach = rect.inflate(-size / 2.0);
    let at = Point::new(
        (rect.left + rect.width() * color.saturation).clamp(reach.left, reach.right),
        (rect.top + rect.height() * (1.0 - color.value)).clamp(reach.top, reach.bottom),
    );
    knob(b, at, size, color.rgb());
    let key = key((id, "sv"));
    b.hit(
        key,
        rect,
        Role::ColorWell,
        &format!(
            "Saturation {:.0}%, brightness {:.0}%. Arrow keys adjust color",
            color.saturation * 100.0,
            color.value * 100.0
        ),
        action,
        Behavior::Drag,
    );
    b.focus_ring(key, rect, radius);
}

/// The strip of hues. `action` receives drags.
pub fn hue<A: Clone>(b: &mut Builder<'_, A>, id: Key, rect: Rect, color: Hsv, action: A) {
    static HUE: OnceLock<Arc<Image>> = OnceLock::new();
    let image = HUE
        .get_or_init(|| {
            gradient(360, 1, |x, _| {
                Hsv {
                    hue: x as f32,
                    saturation: 1.0,
                    value: 1.0,
                }
                .rgb()
            })
        })
        .clone();
    let radius = rect.height() / 2.0;
    b.list.ops.push(Op::RoundedImage {
        rect,
        image,
        opacity: 1.0,
        source: None,
        radius,
    });
    let size = rect.height() + b.px(4.0);
    let x = (rect.left + rect.width() * color.hue / 360.0).clamp(rect.left + radius, rect.right - radius);
    let full = Hsv {
        hue: color.hue,
        saturation: 1.0,
        value: 1.0,
    };
    knob(b, Point::new(x, (rect.top + rect.bottom) / 2.0), size, full.rgb());
    let key = key((id, "hue"));
    b.hit(
        key,
        rect.inflate(b.px(4.0)),
        Role::Slider,
        &format!("Hue, {:.0} degrees", color.hue),
        action,
        Behavior::Drag,
    );
    b.semantics(
        key,
        Semantics::Range {
            value: color.hue as f64,
            min: 0.0,
            max: 359.0,
            step: 1.0,
        },
    );
    b.focus_ring(key, rect, radius);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn color_model_round_trips_primaries_greys_and_custom_colors() {
        for rgb in [
            [255, 0, 0],
            [0, 255, 0],
            [0, 0, 255],
            [0, 0, 0],
            [255, 255, 255],
            [128, 128, 128],
            [139, 158, 183],
            [27, 211, 107],
        ] {
            assert_eq!(Hsv::from_rgb(rgb).rgb(), rgb);
        }
    }

    #[test]
    fn pointer_covers_the_square_and_hue_strip_and_clamps_at_edges() {
        let hsv = Hsv::from_rgb([255, 0, 0]);
        let r = Rect::new(10.0, 20.0, 100.0, 100.0);
        assert_eq!(
            hsv.at(Part::SaturationValue, r, Point::new(-100.0, -100.0))
                .rgb(),
            [255; 3]
        );
        assert_eq!(
            hsv.at(Part::SaturationValue, r, Point::new(999.0, 999.0))
                .rgb(),
            [0; 3]
        );
        assert_eq!(
            hsv.at(Part::Hue, r, Point::new(60.0, 20.0)).rgb(),
            [0, 255, 255]
        );
    }
}
