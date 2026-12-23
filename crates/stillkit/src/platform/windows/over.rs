//! Memory of ours as a WIC bitmap. Direct2D draws right into the DIB section that a layered
//! window is shown from, instead of into a bitmap of its own, whose pixels would have to be
//! copied and kept a second time for as long as the window is open.

use windows::Win32::Foundation::{E_INVALIDARG, E_NOTIMPL};
use windows::Win32::Graphics::Imaging::{
    GUID_WICPixelFormat32bppPBGRA, IWICBitmap, IWICBitmap_Impl, IWICBitmapLock, IWICBitmapLock_Impl,
    IWICBitmapSource_Impl, IWICPalette, WICRect,
};
use windows::core::{GUID, Ref, Result, implement};

/// `width`×`height` premultiplied BGRA pixels without gaps between the rows.
#[implement(IWICBitmap)]
struct Over {
    pixels: *mut u8,
    width: u32,
    height: u32,
}

/// # Safety
/// `pixels` holds `width * height * 4` bytes for as long as the bitmap or a lock of it lives, and
/// is used on this thread only.
pub(super) unsafe fn bitmap(pixels: *mut u8, width: u32, height: u32) -> IWICBitmap {
    Over { pixels, width, height }.into()
}

impl Over {
    /// Where `area` (all of it, when null) begins, and its size.
    fn part(&self, area: *const WICRect) -> Result<(*mut u8, u32, u32)> {
        // SAFETY: null or a rectangle of the caller's, as the interface asks for.
        let Some(area) = (unsafe { area.as_ref() }) else {
            return Ok((self.pixels, self.width, self.height));
        };
        let inside = |at: i32, length: i32, whole: u32| at >= 0 && length > 0 && i64::from(at) + i64::from(length) <= i64::from(whole);
        if !inside(area.X, area.Width, self.width) || !inside(area.Y, area.Height, self.height) {
            return Err(E_INVALIDARG.into());
        }
        let at = (area.Y as usize * self.width as usize + area.X as usize) * 4;
        // SAFETY: the area lies inside the bitmap.
        Ok((unsafe { self.pixels.add(at) }, area.Width as u32, area.Height as u32))
    }
}

impl IWICBitmapSource_Impl for Over_Impl {
    fn GetSize(&self, width: *mut u32, height: *mut u32) -> Result<()> {
        // SAFETY: the caller's out-pointers.
        unsafe { (*width, *height) = (self.width, self.height) };
        Ok(())
    }

    fn GetPixelFormat(&self) -> Result<GUID> {
        Ok(GUID_WICPixelFormat32bppPBGRA)
    }

    fn GetResolution(&self, x: *mut f64, y: *mut f64) -> Result<()> {
        // SAFETY: the caller's out-pointers.
        unsafe { (*x, *y) = (96.0, 96.0) };
        Ok(())
    }

    fn CopyPalette(&self, _: Ref<IWICPalette>) -> Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn CopyPixels(&self, area: *const WICRect, stride: u32, size: u32, to: *mut u8) -> Result<()> {
        let (from, width, height) = self.part(area)?;
        let row = width as usize * 4;
        if (stride as usize) < row || (size as usize) < (height as usize - 1) * stride as usize + row {
            return Err(E_INVALIDARG.into());
        }
        for y in 0..height as usize {
            // SAFETY: both rows lie inside their buffers, by the checks above and in `part`.
            unsafe { std::ptr::copy_nonoverlapping(from.add(y * self.width as usize * 4), to.add(y * stride as usize), row) };
        }
        Ok(())
    }
}

impl IWICBitmap_Impl for Over_Impl {
    fn Lock(&self, area: *const WICRect, _: u32) -> Result<IWICBitmapLock> {
        let (pixels, width, height) = self.part(area)?;
        Ok(Lock { pixels, width, height, stride: self.width * 4 }.into())
    }

    fn SetPalette(&self, _: Ref<IWICPalette>) -> Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn SetResolution(&self, _: f64, _: f64) -> Result<()> {
        Ok(())
    }
}

/// A part of the bitmap in use. Drawing and reading never overlap: both happen on one thread, one
/// after the other.
#[implement(IWICBitmapLock)]
struct Lock {
    pixels: *mut u8,
    width: u32,
    height: u32,
    stride: u32,
}

impl IWICBitmapLock_Impl for Lock_Impl {
    fn GetSize(&self, width: *mut u32, height: *mut u32) -> Result<()> {
        // SAFETY: the caller's out-pointers.
        unsafe { (*width, *height) = (self.width, self.height) };
        Ok(())
    }

    fn GetStride(&self) -> Result<u32> {
        Ok(self.stride)
    }

    fn GetDataPointer(&self, size: *mut u32, pixels: *mut *mut u8) -> Result<()> {
        // SAFETY: the caller's out-pointers.
        unsafe { (*size, *pixels) = ((self.height - 1) * self.stride + self.width * 4, self.pixels) };
        Ok(())
    }

    fn GetPixelFormat(&self) -> Result<GUID> {
        Ok(GUID_WICPixelFormat32bppPBGRA)
    }
}

#[cfg(test)]
mod tests {
    use crate::{DisplayList, Op, PixelRect, Rect, Rgba, Ui, render::Canvas};

    fn frame(blue: u8) -> DisplayList {
        let fill = |x: f32, color| Op::Fill { rect: Rect::new(x, 5.0, x + 200.0, 90.0), radius: 14.0, color };
        DisplayList {
            ops: vec![
                fill(10.0, Rgba::rgb8([200, 40, blue], 0.4)),
                Op::RoundedClipped {
                    rect: Rect::new(20.0, 20.0, 290.0, 80.0),
                    radius: 20.0,
                    ops: vec![fill(90.0, Rgba::rgb8([20, 240, blue], 0.8))].into(),
                },
            ],
            ..Default::default()
        }
    }

    #[test]
    fn drawing_into_our_own_memory_gives_the_same_picture() {
        const SIZE: (u32, u32) = (301, 97);
        let mut ui = Ui::new().unwrap();
        let mut pixels = vec![0u8; (SIZE.0 * SIZE.1 * 4) as usize];
        // SAFETY: the pixels outlive the canvas, and are looked at only between two draws.
        let over = unsafe { Canvas::over(&ui, pixels.as_mut_ptr(), SIZE.0, SIZE.1).unwrap() };
        let own = Canvas::new(&ui, SIZE.0, SIZE.1).unwrap();
        let part = PixelRect { x: 33, y: 11, width: 140, height: 40 };
        for (blue, areas) in [(0, &[PixelRect::full(SIZE.0, SIZE.1)][..]), (255, &[part])] {
            for canvas in [&over, &own] {
                canvas.draw_regions(&mut ui.text, &frame(blue), areas).unwrap();
            }
            own.read(PixelRect::full(SIZE.0, SIZE.1), |row, bytes| {
                let start = (row * SIZE.0 * 4) as usize;
                assert!(pixels[start..start + bytes.len()] == *bytes, "row {row}");
            })
            .unwrap();
        }
        assert!(pixels.iter().any(|&p| p != 0));
    }

    /// `cargo test --release -p stillkit over:: -- --ignored --nocapture`
    #[test]
    #[ignore = "measures"]
    fn a_frame_of_a_widget_without_the_copy() {
        const SIZE: (u32, u32) = (640, 420);
        let mut ui = Ui::new().unwrap();
        let mut pixels = vec![0u8; (SIZE.0 * SIZE.1 * 4) as usize];
        // SAFETY: as above.
        let over = unsafe { Canvas::over(&ui, pixels.as_mut_ptr(), SIZE.0, SIZE.1).unwrap() };
        let own = Canvas::new(&ui, SIZE.0, SIZE.1).unwrap();
        let mut second = vec![0u8; pixels.len()];
        let all = PixelRect::full(SIZE.0, SIZE.1);
        for _ in 0..3 {
            let started = std::time::Instant::now();
            (0..200).for_each(|i| over.draw(&mut ui.text, &frame(i as u8), all).unwrap());
            let ours = started.elapsed() / 200;
            let started = std::time::Instant::now();
            for i in 0..200 {
                own.draw(&mut ui.text, &frame(i as u8), all).unwrap();
                own.read(all, |row, bytes| second[(row * SIZE.0 * 4) as usize..][..bytes.len()].copy_from_slice(bytes)).unwrap();
            }
            println!("straight {ours:?}, with a copy {:?}", started.elapsed() / 200);
        }
    }
}
