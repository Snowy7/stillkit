#![cfg(windows)]
//! The built-in system backdrop (docs/ui.md, "System backdrop"): DWM's frost in a window of its
//! own directly under a CPU surface, made on the first open and gone with the last close; and an
//! installed backdrop always winning over it. Live windows show (never activated, no input).
//! The frost checks skip, saying so, where the system backdrop is unavailable (Windows 10,
//! transparency off, or a session where no compositor or desktop window target can be made); the
//! unavailable path itself is checked everywhere by making each step fail.

use std::cell::Cell;
use std::rc::Rc;

use stillkit::glass::{self, Backdrop, Glass, GlassMaterial, Shape};
use stillkit::platform::Render;
use stillkit::platform::windows::glass::system;
use stillkit::platform::windows::system_backdrop::{Step, SystemBackdrop};
use stillkit::{DisplayList, Kind, Op, Rect, Rgba, Role, Surface, Ui};
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::UI::WindowsAndMessaging::{GW_HWNDNEXT, GetWindow, GetWindowRect, IsWindow, IsWindowVisible};

const SIZE: (u32, u32) = (200, 120);
const FROST: GlassMaterial = GlassMaterial {
    clarity: 0.35,
    blur: 24.0,
    refraction: 0.0,
    highlight: 0.0,
    tint: Rgba::new(0.1, 0.1, 0.12, 0.4),
};

fn body() -> DisplayList {
    DisplayList {
        ops: vec![Op::Fill { rect: Rect::new(0.0, 0.0, 200.0, 120.0), radius: 16.0, color: Rgba::HIT }],
        ..Default::default()
    }
}

fn glass(body: Rect) -> Option<Glass> {
    Some(Glass { body, radius: 16.0, material: FROST })
}

fn shown(ui: &mut Ui, at: (i32, i32)) -> Surface {
    let mut s = Surface::new(Kind::Popup { activate: false }, "frost test", Role::Dialog).unwrap();
    s.present(ui, at, SIZE, body()).unwrap();
    s.show();
    s.set_glass(glass(Rect::new(0.0, 0.0, 200.0, 120.0)));
    s
}

/// Whether the system backdrop can make frost here; says so when it can't.
fn frost_here(system: &SystemBackdrop) -> bool {
    let available = system.available();
    if !available {
        eprintln!("skipped: the system backdrop is unavailable here (Windows 10, transparency off, or no usable composition)");
    }
    available
}

fn rect(window: HWND) -> (i32, i32, i32, i32) {
    let mut r = RECT::default();
    // SAFETY: a query into a local.
    unsafe { GetWindowRect(window, &mut r) }.unwrap();
    (r.left, r.top, r.right, r.bottom)
}

fn under(window: HWND) -> Option<HWND> {
    // SAFETY: a z-order query.
    unsafe { GetWindow(window, GW_HWNDNEXT) }.ok()
}

#[test]
fn frost_sits_directly_under_its_surface_and_follows_it() {
    let mut ui = Ui::new().unwrap();
    let system = system();
    if !frost_here(&system) {
        return;
    }
    let mut s = shown(&mut ui, (120, 140));
    assert!(s.has_glass() && s.glass_available() && system.active());
    let frost = system.window(s.hwnd()).expect("a frost window");
    assert_eq!(under(s.hwnd()), Some(frost), "directly under its surface");
    assert_eq!(rect(frost), (120, 140, 320, 260), "the body on screen");

    s.move_to((400, 300)).unwrap();
    assert_eq!(rect(frost), (400, 300, 600, 420), "placed with the move");
    s.set_glass(glass(Rect::new(10.0, 10.0, 100.0, 50.0)));
    assert_eq!(rect(frost), (410, 310, 510, 360), "reshaped");
    assert_eq!(under(s.hwnd()), Some(frost));

    // The last frost closed: everything goes, and comes back on the next show.
    s.hide();
    assert!(!system.active() && !s.has_glass());
    // SAFETY: a liveness query of a handle we no longer own.
    assert!(!unsafe { IsWindow(Some(frost)) }.as_bool(), "the frost window was destroyed");
    s.show();
    let again = system.window(s.hwnd()).expect("reopened on show");
    assert_eq!(under(s.hwnd()), Some(again));
    drop(s);
    assert!(!system.active());
}

#[test]
fn the_compositor_stays_while_any_frost_is_open() {
    let mut ui = Ui::new().unwrap();
    let system = system();
    if !frost_here(&system) {
        return;
    }
    let a = shown(&mut ui, (100, 100));
    let b = shown(&mut ui, (360, 100));
    let frost_a = system.window(a.hwnd()).unwrap();
    a.hide();
    assert!(system.active(), "b's frost is still open");
    assert!(system.window(a.hwnd()).is_none());
    // SAFETY: a visibility query of our own window.
    assert!(!unsafe { IsWindowVisible(frost_a) }.as_bool(), "a's frost hides with a");
    a.show();
    assert_eq!(system.window(a.hwnd()), Some(frost_a), "kept while closed, shown again");
    a.hide();
    b.hide();
    assert!(!system.active());
}

/// Opens a frost on a thread of its own, which then exits; `false` where there is none.
fn frost_on_a_new_thread() -> bool {
    std::thread::spawn(|| {
        let mut ui = Ui::new().unwrap();
        let system = system();
        if !frost_here(&system) {
            return false;
        }
        let s = shown(&mut ui, (100, 100));
        assert!(s.has_glass() && system.window(s.hwnd()).is_some());
        true
    })
    .join()
    .unwrap()
}

#[test]
fn a_thread_after_a_finished_frost_thread_gets_its_own() {
    if !frost_on_a_new_thread() {
        return;
    }
    // The first UI thread is gone. A compositor from a factory cached by it was an access
    // violation here; each thread now makes its own.
    assert!(frost_on_a_new_thread());
}

#[test]
fn without_usable_composition_views_get_their_fill_and_nothing_crashes() {
    let mut ui = Ui::new().unwrap();
    let system = system();
    glass::set_style(Some(FROST));
    for step in [Step::Queue, Step::Compositor, Step::Window, Step::Target, Step::Brush] {
        system.fail_at(Some(step));
        assert!(!system.available() && !glass::cpu_backdrop(), "{step:?}: unavailable, so Auto doesn't count on it");
        let s = shown(&mut ui, (100, 100));
        assert!(!s.glass_available(), "{step:?}: views draw their fill");
        assert!(!s.has_glass() && !system.active() && system.window(s.hwnd()).is_none(), "{step:?}: no frost was made");
    }
    system.fail_at(None);
    glass::set_style(None);
}

#[test]
fn a_failed_open_closes_its_frost_and_turns_the_backdrop_off() {
    let mut ui = Ui::new().unwrap();
    let system = system();
    if !frost_here(&system) {
        return;
    }
    let a = shown(&mut ui, (100, 100));
    // The probe still passes (it never places a frost); the next open fails while placing.
    system.fail_at(Some(Step::Place));
    let b = shown(&mut ui, (360, 100));
    assert!(!b.has_glass() && system.window(b.hwnd()).is_none(), "b got no frost");
    assert!(!system.available() && !b.glass_available(), "views draw their fill from now on");
    assert!(system.window(a.hwnd()).is_some(), "a's frost was fine and stays");
    a.hide();
    assert!(!system.active(), "the last open frost closed: everything goes");
    system.fail_at(None);
    assert!(system.available(), "probed again");
}

/// An installed backdrop that records what it is asked.
#[derive(Default)]
struct Recorder {
    opened: Cell<u32>,
}

impl Backdrop for Recorder {
    fn available(&self) -> bool {
        false
    }
    fn open(&self, _: HWND, _: Shape, _: f32, _: &GlassMaterial) -> bool {
        self.opened.set(self.opened.get() + 1);
        true
    }
    fn place(&self, _: HWND, _: Shape, _: f32) {}
    fn material(&self, _: HWND, _: &GlassMaterial) {}
    fn close(&self, _: HWND) {}
}

#[test]
fn an_installed_backdrop_always_wins_even_when_unavailable() {
    let mut ui = Ui::new().unwrap();
    let recorder = Rc::new(Recorder::default());
    glass::install(recorder.clone());
    let s = shown(&mut ui, (100, 100));
    assert_eq!(recorder.opened.get(), 1, "the installed backdrop got the glass");
    assert!(!system().active(), "the system backdrop made nothing");
    assert!(!glass::available() && !s.glass_available(), "views draw their fill: the engine is gone");
    glass::set_style(Some(FROST));
    assert!(glass::cpu_backdrop());
    assert_eq!(Render::Auto.resolve(glass::wanted(), glass::cpu_backdrop()), Render::Cpu);
}

#[test]
fn auto_goes_gpu_only_for_glass_no_cpu_backdrop_draws_in_full() {
    let gpu = if cfg!(feature = "gpu") { Render::Gpu } else { Render::Cpu };
    assert_eq!(Render::Auto.resolve(false, false), Render::Cpu);
    assert_eq!(Render::Auto.resolve(true, true), Render::Cpu);
    assert_eq!(Render::Auto.resolve(true, false), gpu);
    // No backdrop installed: frost is the system's when it is available; a lens never is.
    glass::set_style(Some(FROST));
    assert_eq!(glass::cpu_backdrop(), system().available());
    glass::set_style(Some(GlassMaterial { refraction: 0.6, highlight: 0.75, ..FROST }));
    assert!(!glass::cpu_backdrop(), "a lensed material needs the GPU or an engine");
    glass::set_style(None);
    assert!(!glass::cpu_backdrop());
}

#[test]
fn a_desktop_surface_keeps_its_frost_inside_the_desktop_band() {
    use windows::Win32::UI::WindowsAndMessaging::FindWindowW;
    // SAFETY: a lookup of Explorer's desktop window.
    let Ok(progman) = (unsafe { FindWindowW(windows::core::w!("Progman"), None) }) else {
        eprintln!("no Explorer desktop here");
        return;
    };
    let system = system();
    if !frost_here(&system) {
        return;
    }
    let mut ui = Ui::new().unwrap();
    let mut s = Surface::new(Kind::DesktopChild { parent: progman }, "desktop frost", Role::Pane).unwrap();
    s.present(&mut ui, (140, 160), SIZE, body()).unwrap();
    s.show();
    s.set_glass(glass(Rect::new(0.0, 0.0, 200.0, 120.0)));
    let frost = system.window(s.hwnd()).expect("a frost window");
    assert_eq!(under(s.hwnd()), Some(frost));
    assert!(s.desktop_order_valid(), "the frost counts as part of the band");
    assert!(!s.keep_above_desktop().unwrap(), "no repair needed");
    assert_eq!(under(s.hwnd()), Some(frost));
}

#[test]
fn app_windows_never_get_the_system_frost() {
    let app = Surface::new(Kind::App { min: (200, 120) }, "app", Role::Window).unwrap();
    assert!(!app.glass_available(), "a CPU app window draws opaque");
    app.set_glass(glass(Rect::new(0.0, 0.0, 200.0, 120.0)));
    assert!(!app.has_glass() && !system().active());
}

/// Measure the composed pixels, not just the existence of an HWND. All sample
/// points lie inside the test pattern. Neither window takes keyboard focus.
#[test]
#[ignore = "shows an owned striped panel on the input desktop for about one second"]
fn frost_suppresses_sharp_detail_and_tracks_radius() {
    use windows::Win32::Graphics::Gdi::{GetDC, GetPixel, ReleaseDC};
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, PeekMessageW, DispatchMessageW, MSG, PM_REMOVE};
    use std::time::{Duration, Instant};
    let mut ui = Ui::new().unwrap();
    let system = system();
    assert!(system.available());
    let at = (120, 140);
    let size = (384, 192);
    let area = Rect::new(0., 0., 384., 192.);
    let mut stripes = Surface::new(Kind::Popup { activate: false }, "Frost sample", Role::Dialog).unwrap();
    let mut pattern = DisplayList::default();
    let white = Rgba::new(1., 1., 1., 1.);
    pattern.ops.push(Op::Fill { rect: area, radius: 0., color: Rgba::new(0., 0., 0., 1.) });
    for i in 0..48 {
        pattern.ops.push(Op::Fill { rect: Rect::new((8*i) as f32, 0., 4., 96.), radius: 0., color: white });
    }
    pattern.ops.push(Op::Fill { rect: Rect::new(192., 96., 192., 96.), radius: 0., color: white });
    // SAFETY: query only, no change to activation.
    let focus = unsafe { GetForegroundWindow() };
    stripes.present(&mut ui, at, size, pattern).unwrap();
    stripes.show();
    let mut plate = Surface::new(Kind::Popup { activate: false }, "Frost probe", Role::Dialog).unwrap();
    plate.present(&mut ui, at, size, DisplayList {
        ops: vec![Op::Fill { rect: area, radius: 0., color: Rgba::HIT }],
        ..Default::default()
    }).unwrap();
    plate.show();
    let measure = |blur| {
        let material = GlassMaterial { blur, tint: Rgba::new(0., 0., 0., 0.17), ..FROST };
        plate.set_glass(Some(Glass { body: area, radius: 8., material }));
        let deadline = Instant::now() + Duration::from_millis(300);
        while Instant::now() < deadline {
            let mut msg = MSG::default();
            // SAFETY: dispatch only messages for this test thread.
            unsafe {
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    DispatchMessageW(&msg);
                }
            }
            std::thread::sleep(Duration::from_millis(8));
        }
        let frost = system.window(plate.hwnd()).unwrap();
        assert_eq!(under(plate.hwnd()), Some(frost));
        assert_eq!(under(frost), Some(stripes.hwnd()));
        assert_eq!(rect(stripes.hwnd()), (120, 140, 504, 332));
        let red = |x, y| {
            let point = windows::Win32::Foundation::POINT { x: at.0 + x, y: at.1 + y };
            // SAFETY: sample only owned test pixels. Release the screen DC on
            // the same thread before checking for a sampling error.
            unsafe {
                use windows::Win32::UI::WindowsAndMessaging::WindowFromPoint;
                assert_eq!(WindowFromPoint(point), plate.hwnd(), "test panel obstructed");
                let dc = GetDC(None);
                assert!(!dc.is_invalid());
                let pixel = GetPixel(dc, point.x, point.y);
                ReleaseDC(None, dc);
                assert_ne!(pixel.0, u32::MAX);
                (pixel.0 & 255) as i32
            }
        };
        let fine = (0..8).map(|i| (red(162 + i*8,48) - red(166 + i*8,48)).abs()).sum::<i32>() / 8;
        let edge = red(211,144) - red(172,144);
        eprintln!("blur {blur}: stripe contrast {fine}, broad edge contrast {edge}");
        (fine, edge)
    };
    let clear = measure(0.);
    let normal = measure(6.);
    let strong = measure(40.);
    plate.hide();
    stripes.hide();
    // SAFETY: query activation after the panel closes.
    assert_eq!(unsafe { GetForegroundWindow() }, focus);
    assert!(clear.0 > 150, "unobscured reference pattern");
    assert!(normal.0 < 15 && strong.0 < 15, "sharp stripes leaked through");
    assert!(normal.1 > strong.1 + 10, "blur strength did not change");
}
