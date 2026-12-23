//! Opt-in per-pixel-alpha rendering for an owned app window. Existing app surfaces retain
//! their opaque rendering path. This helper keeps the native resize/snap frame and the kit's
//! client-coordinate hits, but presents software pixels through UpdateLayeredWindow.
use crate::{DisplayList, Op, PixelRect, Rect, Rgba, Surface, Ui, moved::moved, render::Canvas};
use anyhow::{Result, ensure};
use windows::Win32::{
    Foundation::*,
    Graphics::Gdi::*,
    UI::{
        HiDpi::GetDpiForWindow,
        Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
        WindowsAndMessaging::*,
    },
};

struct Bitmap {
    dc: HDC,
    bitmap: HBITMAP,
    previous: HGDIOBJ,
    bits: *mut u8,
    width: u32,
}
impl Bitmap {
    fn new(width: u32, height: u32) -> Result<Self> {
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width as i32,
                biHeight: -(height as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        // SAFETY: owns this DC and its selected DIB; the old object is restored before deletion.
        unsafe {
            let dc = CreateCompatibleDC(None);
            let mut bits = std::ptr::null_mut();
            let bitmap = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0)
                .inspect_err(|_| {
                    let _ = DeleteDC(dc);
                })?;
            let previous = SelectObject(dc, bitmap.into());
            Ok(Self {
                dc,
                bitmap,
                previous,
                bits: bits.cast(),
                width,
            })
        }
    }
}
impl Drop for Bitmap {
    fn drop(&mut self) {
        // SAFETY: these handles belong to this bitmap; restore its old selected object first.
        unsafe {
            SelectObject(self.dc, self.previous);
            let _ = DeleteObject(self.bitmap.into());
            let _ = DeleteDC(self.dc);
        }
    }
}

/// `list` without the one clip that only rounds the whole window, and that clip's radius.
/// Direct2D would draw all of it a second time, on a surface as large as the window, for the
/// few pixels at the corners.
pub(crate) fn unrounded(list: &DisplayList, client: (u32, u32)) -> Option<(f32, DisplayList)> {
    let [Op::RoundedClipped { rect, radius, ops }] = &list.ops[..] else { return None };
    (*rect == Rect::new(0.0, 0.0, client.0 as f32, client.1 as f32))
        .then(|| (*radius, DisplayList { ops: ops.to_vec(), ..list.clone() }))
}

/// Cuts the corners of a window out of its rows of pixels.
struct Corners {
    /// Of the window, in the bitmap: left, top, right and bottom.
    rect: [i32; 4],
    side: i32,
    /// How much of each pixel of the top left corner stays, of 255.
    stays: Vec<u8>,
}
impl Corners {
    fn new(rect: [i32; 4], radius: f32) -> Self {
        let side = radius.ceil() as i32;
        let stays = (0..side * side).map(|i| {
            const FINE: i32 = 8;
            let at = |cell: i32, i: i32| radius - (cell as f32 + (i as f32 + 0.5) / FINE as f32);
            let inside = (0..FINE * FINE).filter(|k| at(i % side, k % FINE).hypot(at(i / side, k / FINE)) <= radius);
            (inside.count() as i32 * 255 / (FINE * FINE)) as u8
        });
        Self { rect, side, stays: stays.collect() }
    }

    /// `row` is premultiplied BGRA, from `x` on line `y` of the bitmap.
    fn cut(&self, x: i32, y: i32, row: &mut [u8]) {
        let [left, top, right, bottom] = self.rect;
        let down = (y - top).min(bottom - 1 - y);
        if !(0..self.side).contains(&down) {
            return;
        }
        let end = x + (row.len() / 4) as i32;
        for at in (left.max(x)..(left + self.side).min(end)).chain((right - self.side).max(x)..right.min(end)) {
            let across = (at - left).min(right - 1 - at).max(0);
            let stays = u32::from(self.stays[(down * self.side + across) as usize]);
            let pixel = &mut row[(at - x) as usize * 4..][..4];
            for part in pixel.iter_mut() {
                *part = ((u32::from(*part) * stays + 127) / 255) as u8;
            }
            // The corner still takes the pointer, as the rest of the frame does.
            pixel[3] = pixel[3].max(1);
        }
    }
}

/// A software alpha canvas attached to one app surface. Disable it before returning to
/// `Surface::present`; dropping it releases both bitmaps and the HWND subclass.
pub struct LayeredApp {
    hwnd: HWND,
    enabled: bool,
    pixels: Option<(Canvas, Bitmap)>,
    size: (u32, u32),
    offset: (i32, i32),
    origin: (i32, i32),
}
impl LayeredApp {
    /// Creates a new instance.
    pub fn new(surface: &Surface) -> Result<Self> {
        let hwnd = surface.hwnd();
        // SAFETY: a static subclass of our own HWND, removed on drop.
        ensure!(
            // SAFETY: a static subclass on this surface's HWND, removed before it is destroyed.
            unsafe { SetWindowSubclass(hwnd, Some(paint), 0x171, 0) }.as_bool(),
            "attaching alpha app canvas"
        );
        Ok(Self {
            hwnd,
            enabled: false,
            pixels: None,
            size: (0, 0),
            offset: (0, 0),
            origin: (0, 0),
        })
    }

    /// Enable before computing layout. The layered client includes the restored
    /// window's resize frame, which Windows normally leaves outside the client.
    pub fn set_enabled(&mut self, enabled: bool) {
        if self.enabled == enabled {
            return;
        }
        // SAFETY: changes only this owned app window's extended style. No global composition state.
        unsafe {
            let style = GetWindowLongPtrW(self.hwnd, GWL_EXSTYLE);
            SetWindowLongPtrW(
                self.hwnd,
                GWL_EXSTYLE,
                if enabled {
                    style | WS_EX_LAYERED.0 as isize
                } else {
                    style & !(WS_EX_LAYERED.0 as isize)
                },
            );
            let _ = SetWindowPos(
                self.hwnd,
                None,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            );
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
        self.enabled = enabled;
        self.pixels = None;
    }

    /// Frees the pixels of a window where nothing moves: Windows keeps showing the last frame,
    /// and the next one is drawn whole.
    pub fn rest(&mut self) {
        self.pixels = None;
    }

    /// Present.
    pub fn present(
        &mut self,
        surface: &mut Surface,
        ui: &mut Ui,
        list: DisplayList,
    ) -> Result<bool> {
        ensure!(
            self.enabled && self.hwnd == surface.hwnd(),
            "alpha canvas is disabled or belongs to another window"
        );
        let mut window = RECT::default();
        let mut client = POINT::default();
        // SAFETY: read-only geometry queries, with writable locals.
        unsafe {
            GetWindowRect(self.hwnd, &mut window)?;
            ClientToScreen(self.hwnd, &mut client).ok()?;
        }
        let size = (
            (window.right - window.left).max(1) as u32,
            (window.bottom - window.top).max(1) as u32,
        );
        let offset = (client.x - window.left, client.y - window.top);
        let origin = (window.left, window.top);
        let resized = self.pixels.is_none() || size != self.size || offset != self.offset;
        let pixels = |area: Rect| area.offset(offset.0 as f32, offset.1 as f32).pixels(size.0, size.1);
        let moved = if resized { None } else { moved(surface.shown(), &list) };
        let moved = moved.and_then(|m| Some((pixels(m.area)?, m)));
        // Changes far apart (a hover and a meter) each repaint alone.
        let regions: Vec<PixelRect> = if resized {
            vec![PixelRect::full(size.0, size.1)]
        } else if let Some((_, moved)) = &moved {
            moved.damage.iter().copied().filter_map(pixels).collect()
        } else {
            list.damage_regions(surface.shown()).into_iter().filter_map(pixels).collect()
        };
        // What to hand to Windows: all that was drawn or copied.
        let shown: Vec<PixelRect> = moved.iter().map(|(area, _)| *area).chain(regions.iter().copied()).collect();
        let damage = shown
            .iter()
            .map(|area| area.to_rect())
            .reduce(Rect::union)
            .and_then(|area| area.pixels(size.0, size.1));
        if resized {
            self.pixels = None;
            self.pixels = Some((
                Canvas::new(ui, size.0, size.1)?,
                Bitmap::new(size.0, size.1)?,
            ));
        }
        if damage.is_some() {
            // Kept again only once drawn: a frame that fails halfway leaves nothing to add to.
            let (canvas, bitmap) = self.pixels.take().expect("allocated above");
            let client = surface.client_size();
            let whole = unrounded(&list, client);
            let corners = whole.as_ref().filter(|(radius, _)| *radius > 0.0).map(|(radius, _)| {
                let (left, top) = offset;
                Corners::new([left, top, left + client.0 as i32, top + client.1 as i32], *radius)
            });
            let mut translated = whole.as_ref().map_or(&list, |(_, list)| list).translated(offset.0 as f32, offset.1 as f32);
            // Keep the invisible native resize frame hit-testable too.
            translated.ops.insert(
                0,
                Op::Fill {
                    rect: Rect::new(0.0, 0.0, size.0 as f32, size.1 as f32),
                    radius: 0.0,
                    color: Rgba::HIT,
                },
            );
            if let Some((area, moved)) = &moved {
                canvas.shift(*area, moved.by)?;
            }
            canvas.draw_regions(&mut ui.text, &translated, &regions)?;
            canvas.read_regions(&shown, |area, row, bytes| {
                let at = (area.y + row) as usize * bitmap.width as usize * 4 + area.x as usize * 4;
                // SAFETY: `area` is clipped to this live DIB's allocation above, which nothing
                // else reads or writes meanwhile.
                let line = unsafe { std::slice::from_raw_parts_mut(bitmap.bits.add(at), bytes.len()) };
                line.copy_from_slice(bytes);
                if let Some(corners) = &corners {
                    corners.cut(area.x as i32, (area.y + row) as i32, line);
                }
            })?;
            self.pixels = Some((canvas, bitmap));
        }
        if damage.is_some() || origin != self.origin {
            let at = POINT {
                x: origin.0,
                y: origin.1,
            };
            let size = SIZE {
                cx: size.0 as i32,
                cy: size.1 as i32,
            };
            let zero = POINT::default();
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
                ..Default::default()
            };
            let dirty = damage.map(|area| RECT {
                left: area.x as i32,
                top: area.y as i32,
                right: (area.x + area.width) as i32,
                bottom: (area.y + area.height) as i32,
            });
            let info = UPDATELAYEREDWINDOWINFO {
                cbSize: size_of::<UPDATELAYEREDWINDOWINFO>() as u32,
                pptDst: &at,
                psize: &size,
                hdcSrc: self.pixels.as_ref().expect("allocated above").1.dc,
                pptSrc: &zero,
                pblend: &blend,
                dwFlags: ULW_ALPHA,
                prcDirty: if resized {
                    std::ptr::null()
                } else {
                    dirty.as_ref().map_or(std::ptr::null(), |r| r)
                },
                ..Default::default()
            };
            // SAFETY: every pointer refers to a live local or owned DIB until the call returns.
            unsafe {
                UpdateLayeredWindowIndirect(self.hwnd, &info).ok()?;
            }
        }
        self.size = size;
        self.offset = offset;
        self.origin = origin;
        surface.record_layered_app_size(surface.client_size());
        surface.set_shown(list);
        Ok(damage.is_some())
    }
}
impl Drop for LayeredApp {
    fn drop(&mut self) {
        // SAFETY: removes exactly the static subclass this helper registered.
        unsafe {
            let _ = RemoveWindowSubclass(self.hwnd, Some(paint), 0x171);
        }
    }
}

fn resize_edge(window: RECT, x: i32, y: i32, dpi: u32) -> Option<u32> {
    let edge = (5 * dpi.max(96) as i32 + 48) / 96;
    let corner = 3 * edge;
    let (l, r) = (x - window.left, window.right - 1 - x);
    let (t, b) = (y - window.top, window.bottom - 1 - y);
    if l.min(r).min(t).min(b) < 0 || l.min(r).min(t).min(b) >= edge {
        return None;
    }
    Some(match (l < corner, r < corner, t < corner, b < corner) {
        (true, _, true, _) => HTTOPLEFT,
        (_, true, true, _) => HTTOPRIGHT,
        (true, _, _, true) => HTBOTTOMLEFT,
        (_, true, _, true) => HTBOTTOMRIGHT,
        _ if l < edge => HTLEFT,
        _ if r < edge => HTRIGHT,
        _ if t < edge => HTTOP,
        _ => HTBOTTOM,
    })
}

unsafe extern "system" fn paint(
    hwnd: HWND,
    msg: u32,
    w: WPARAM,
    l: LPARAM,
    _: usize,
    _: usize,
) -> LRESULT {
    if matches!(msg, WM_PAINT | WM_NCCALCSIZE | WM_NCHITTEST)
        // SAFETY: these queries use the live HWND passed to this subclass.
        && unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } & WS_EX_LAYERED.0 as isize != 0
    {
        // SAFETY: no message pointers escape. GetWindowRect writes to a local only.
        unsafe {
            if msg == WM_PAINT {
                let _ = ValidateRect(Some(hwnd), None);
                return LRESULT(0);
            }
            // UpdateLayeredWindow presents the *whole* HWND. A standard non-client
            // frame would leave transparent strips on three sides. Maximized
            // windows still need Windows' off-screen frame adjustment.
            if !IsZoomed(hwnd).as_bool() && GetWindowLongW(hwnd, GWL_STYLE) as u32 & WS_THICKFRAME.0 != 0 {
                if msg == WM_NCCALCSIZE {
                    return LRESULT(0);
                }
                let mut rect = RECT::default();
                let x = l.0 as i16 as i32;
                let y = (l.0 >> 16) as i16 as i32;
                if GetWindowRect(hwnd, &mut rect).is_ok()
                    && let Some(edge) = resize_edge(rect, x, y, GetDpiForWindow(hwnd))
                {
                    return LRESULT(edge as isize);
                }
            }
        }
    }
    // SAFETY: forwards the original message and parameters to the next registered procedure.
    unsafe { DefSubclassProc(hwnd, msg, w, l) }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn alpha_canvas_covers_the_resize_frame_and_can_return_to_opaque() {
        let mut ui = Ui::new().unwrap();
        let mut surface = Surface::new(
            crate::Kind::App { min: (100, 100) },
            "Alpha canvas test",
            crate::Role::Window,
        )
        .unwrap();
        let original = surface.client_size();
        let list = DisplayList {
            ops: vec![Op::Fill {
                rect: Rect::new(0.0, 0.0, original.0 as f32, original.1 as f32),
                radius: 8.0,
                color: Rgba::new(0.1, 0.2, 0.3, 0.5),
            }],
            ..Default::default()
        };
        surface
            .present(&mut ui, (0, 0), original, list.clone())
            .unwrap();
        let mut alpha = LayeredApp::new(&surface).unwrap();
        alpha.set_enabled(true);
        assert!(alpha.present(&mut surface, &mut ui, list.clone()).unwrap());
        assert_eq!(surface.client_size(), alpha.size);
        assert_eq!(alpha.offset, (0, 0));
        assert!(!alpha.present(&mut surface, &mut ui, list.clone()).unwrap());
        alpha.rest();
        assert!(alpha.present(&mut surface, &mut ui, list.clone()).unwrap(), "drawn whole after a rest");
        surface.place((100, 100, 640, 480));
        let resized = surface.client_size();
        assert_eq!(resized, (640, 480));
        assert!(alpha.present(&mut surface, &mut ui, list.clone()).unwrap());
        assert_eq!(surface.client_size(), resized);
        alpha.set_enabled(false);
        surface.release();
        let restored = surface.client_size();
        surface.present(&mut ui, (0, 0), restored, list.clone()).unwrap();
        assert!(!surface.present(&mut ui, (0, 0), restored, list.clone()).unwrap());
        surface.rest();
        assert!(surface.present(&mut ui, (0, 0), restored, list).unwrap(), "drawn whole after a rest");
        assert!(restored.0 <= resized.0 && restored.1 <= resized.1);
    }

    #[test]
    fn a_window_is_rounded_as_a_clip_would_round_it() {
        let mut ui = Ui::new().unwrap();
        let (w, h) = (40, 30);
        let whole = Rect::new(0.0, 0.0, w as f32, h as f32);
        let fill = Op::Fill { rect: whole, radius: 0.0, color: Rgba::new(0.9, 0.5, 0.1, 0.8) };
        let list = DisplayList {
            ops: vec![Op::RoundedClipped { rect: whole, radius: 8.0, ops: vec![fill].into() }],
            ..Default::default()
        };
        let clipped = crate::render(&mut ui, &list, w, h).unwrap();
        assert!(unrounded(&list, (w + 1, h)).is_none());
        let (radius, inside) = unrounded(&list, (w, h)).unwrap();
        let mut cut = crate::render(&mut ui, &inside, w, h).unwrap();
        let corners = Corners::new([0, 0, w as i32, h as i32], radius);
        for (y, row) in cut.pixels.chunks_exact_mut(w as usize * 4).enumerate() {
            // In two parts, as damage arrives.
            let (a, b) = row.split_at_mut(20);
            corners.cut(0, y as i32, a);
            corners.cut(5, y as i32, b);
        }
        let apart = cut.pixels.iter().zip(&clipped.pixels).map(|(a, b)| a.abs_diff(*b)).max();
        // Direct2D covers a pixel at the very edge a little less than its share.
        assert!(apart.unwrap() <= 40, "{apart:?} of 255 apart");
    }

    #[test]
    fn resize_bands_follow_dpi_and_negative_monitor_origins() {
        let rect = RECT { left: -800, top: -40, right: -160, bottom: 440 };
        assert_eq!(resize_edge(rect, -800, 45, 96), Some(HTLEFT));
        assert_eq!(resize_edge(rect, -161, 435, 96), Some(HTBOTTOMRIGHT));
        assert_eq!(resize_edge(rect, -400, 433, 144), Some(HTBOTTOM));
        assert_eq!(resize_edge(rect, -400, 433, 96), None);
        assert_eq!(resize_edge(rect, -160, 22, 144), None);
        assert_eq!(resize_edge(rect, -744, -20, 144), None);
    }
}
