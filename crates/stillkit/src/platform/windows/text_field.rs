//! Windowless RichEdit. The surface forwards messages synchronously (IME messages contain
//! borrowed pointers); app callbacks still run only from the event queue. RichEdit draws into
//! the same software D2D target as the rest of the surface.
#![allow(non_snake_case)]

use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::rc::Rc;
use std::sync::OnceLock;

use crate::{Rect, Rgba};
use anyhow::{Context, Result};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::ID2D1RenderTarget;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::UI::Controls::RichEdit::*;
use windows::Win32::UI::Input::Ime::*;
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture, SetFocus};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, BSTR, GUID, HRESULT, HSTRING, IUnknown, Interface, implement, s, w};

pub(crate) const WM_TEXT_INVALIDATED: u32 = WM_APP + 120;
const TIMER_BASE: usize = 0x50000;

// The SDK metadata omits textserv.h's UUIDs (windows-rs emits IID=0). Keep its complete ABI,
// with the real host UUID and base UUID for QueryInterface.
/// Internal RichEdit host interface with the SDK's real host UUID.
#[repr(transparent)]
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct TextHost(IUnknown);
// SAFETY: the transparent IUnknown wrapper and HostVTable retain textserv.h's ITextHost2 ABI.
unsafe impl Interface for TextHost {
    type Vtable = HostVTable;
    const IID: GUID = GUID::from_u128(0x13e670f5_1a5a_11cf_abeb_00aa00b65ea1);
}
impl std::fmt::Debug for TextHost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("TextHost").field(&Interface::as_raw(self)).finish()
    }
}
impl windows::core::RuntimeName for TextHost {}
#[repr(C)]
/// Host vtable.
pub(crate) struct HostVTable {
    base: ITextHost2_Vtbl,
}
impl HostVTable {
    const fn new<T: ITextHost2_Impl, const OFFSET: isize>() -> Self {
        Self {
            base: ITextHost2_Vtbl::new::<T, OFFSET>(),
        }
    }
    fn matches(iid: &GUID) -> bool {
        *iid == TextHost::IID || *iid == GUID::from_u128(0x13e670f4_1a5a_11cf_abeb_00aa00b65ea1)
    }
}

/// What light letters are taken to stand on.
const DARK: u32 = 0x1c1c1c;
struct State {
    allow_focus: Cell<bool>,
    /// In use in the window, by `focus` or `prepare`; without that RichEdit draws another view.
    active: Cell<bool>,
    window: HWND,
    rect: Cell<RECT>,
    revision: Cell<u64>,
    posted: Cell<bool>,
    drawing: Cell<bool>,
    multiline: bool,
    /// One line that goes on below where it is too long ([`TextField::wrap_line`]).
    wraps: Cell<bool>,
    tab_leaves: Cell<bool>,
    format: CHARFORMATW,
    paragraph: PARAFORMAT,
    timers: RefCell<Vec<usize>>,
    /// The caret RichEdit asks for (left, top, width, height) and whether it shows: a layered
    /// window never shows the system caret, so `Op::TextField` draws it with the text.
    caret: Cell<(i32, i32, i32, i32)>,
    caret_shown: Cell<bool>,
    /// Typing for an `el` field: the surface asks `el`'s key policy which keys it takes, and
    /// the options below apply (`set_options`). Off for fields apps make themselves.
    el: Cell<bool>,
    password: Cell<bool>,
    read_only: Cell<bool>,
    limit: Cell<Option<u32>>,
    /// Formatting per stretch of text ([`TextField::make_rich`]), instead of one for all of it.
    rich: Cell<bool>,
    filter: RefCell<Option<Rc<Filter>>>,
    /// The key now down was taken by the filter: its character goes nowhere.
    eaten: Cell<bool>,
    /// Whether the letters are light, on something dark.
    light: Cell<bool>,
}
/// See [`TextField::set_filter`].
type Filter = dyn Fn(&TextField, FieldInput) -> bool;

/// What a field's filter sees before the field does.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FieldInput {
    /// A key going down, by its virtual-key code.
    Key(u16, crate::el::Modifiers),
    /// The left button going down in the field, in the surface's pixels.
    Press(i32, i32, crate::el::Modifiers),
}
impl State {
    fn invalidate(&self) {
        // RichEdit can notify while painting; that paint already contains the current state.
        if self.drawing.get() {
            return;
        }
        self.revision.set(self.revision.get().wrapping_add(1));
        if !self.posted.replace(true) {
            // SAFETY: a window notification, carrying no borrowed pointer.
            let sent = unsafe { PostMessageW(Some(self.window), WM_TEXT_INVALIDATED, WPARAM(0), LPARAM(0)) };
            // Not taken (a full queue): the next change tries again.
            self.posted.set(sent.is_ok());
        }
    }
}

#[implement(TextHost)]
struct Host {
    state: Rc<State>,
}

/// A field belongs to one surface/UI thread. Clones share its text services and undo stack.
#[derive(Clone)]
pub struct TextField {
    inner: Rc<Inner>,
}
struct Inner {
    color: Rgba,
    styled: RefCell<Option<(crate::TextStyle, Rgba)>>,
    services: ITextServices2,
    state: Rc<State>,
    _host: TextHost,
}
impl std::fmt::Debug for TextField {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TextField").finish_non_exhaustive()
    }
}
impl PartialEq for TextField {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.inner, &other.inner)
    }
}

impl TextField {
    /// Creates a new instance.
    pub fn new(window: HWND, rect: Rect, multiline: bool, size: f32, color: Rgba) -> Result<Self> {
        let mut format = CHARFORMATW {
            cbSize: size_of::<CHARFORMATW>() as u32,
            dwMask: CFM_FACE | CFM_SIZE | CFM_COLOR,
            yHeight: (size * 15.0) as i32,
            crTextColor: COLORREF(
                (color.r * 255.0) as u32
                    | (((color.g * 255.0) as u32) << 8)
                    | (((color.b * 255.0) as u32) << 16),
            ),
            ..Default::default()
        };
        for (slot, ch) in format.szFaceName.iter_mut().zip("Segoe UI".encode_utf16()) {
            *slot = ch;
        }
        let state = Rc::new(State {
            allow_focus: Cell::new(true),
            active: Cell::default(),
            window,
            rect: Cell::new(winrect(rect)),
            revision: Cell::new(0),
            posted: Cell::new(false),
            drawing: Cell::new(false),
            multiline,
            wraps: Cell::default(),
            tab_leaves: Cell::default(),
            format,
            paragraph: PARAFORMAT {
                cbSize: size_of::<PARAFORMAT>() as u32,
                ..Default::default()
            },
            timers: RefCell::new(Vec::new()),
            caret: Cell::new((0, 0, 1, 0)),
            caret_shown: Cell::new(false),
            el: Cell::new(false),
            password: Cell::new(false),
            read_only: Cell::new(false),
            limit: Cell::new(None),
            rich: Cell::new(false),
            filter: RefCell::new(None),
            eaten: Cell::new(false),
            light: Cell::new(crate::theme::luminance(color) > 0.4),
        });
        let host: TextHost = Host {
            state: state.clone(),
        }
        .into();
        let dll = library()?;
        // SAFETY: Msftedit's documented exports, with the ABI from textserv.h. The DLL stays
        // loaded for the process; host and services stay alive together on this UI thread.
        let services = unsafe {
            type Create =
                unsafe extern "system" fn(*mut c_void, *mut c_void, *mut *mut c_void) -> HRESULT;
            let create: Create = std::mem::transmute(
                GetProcAddress(dll, s!("CreateTextServices")).context("CreateTextServices")?,
            );
            let mut raw = std::ptr::null_mut();
            create(std::ptr::null_mut(), host.as_raw(), &mut raw).ok()?;
            let unknown = IUnknown::from_raw(raw);
            let iid = GetProcAddress(dll, s!("IID_ITextServices2")).context("IID_ITextServices2")?
                as *const GUID;
            let mut raw = std::ptr::null_mut();
            unknown.query(iid, &mut raw).ok()?;
            ITextServices2::from_raw(raw)
        };
        let field = Self {
            inner: Rc::new(Inner {
                color,
                styled: RefCell::new(None),
                services,
                state,
                _host: host,
            }),
        };
        field.send(
            EM_SETEVENTMASK,
            WPARAM(0),
            LPARAM((ENM_CHANGE | ENM_UPDATE | ENM_SELCHANGE) as isize),
        );
        field.send(
            EM_EXLIMITTEXT,
            WPARAM(0),
            LPARAM(if multiline { 500_000 } else { 4096 }),
        );
        Ok(field)
    }
    /// Where the caret is, in the surface's pixels, while it shows (steady: no blink timer).
    pub fn caret(&self) -> Option<Rect> {
        let state = &self.inner.state;
        let (x, y, w, h) = state.caret.get();
        (state.caret_shown.get() && h > 0)
            .then(|| Rect::new(x as f32, y as f32, w.max(1) as f32, h as f32))
    }
    /// The caret as it is drawn with the text in `rect`. An `el` field draws its own.
    pub(crate) fn drawn_caret(&self, rect: Rect) -> Option<(Rect, Rgba)> {
        if self.is_el() {
            return None;
        }
        let at = self.inner.state.rect.get();
        let caret = self.caret()?.offset(rect.left - at.left as f32, rect.top - at.top as f32);
        let color = self.inner.styled.borrow().as_ref().map_or(self.inner.color, |(_, color)| *color);
        rect.contains(caret.center()).then_some((caret, color))
    }
    /// How far a long text is scrolled, how much of it shows, and how tall it all is, in pixels.
    pub fn scrolled(&self) -> (f32, f32, f32) {
        let (mut min, mut max, mut at, mut page, mut on) = (0, 0, 0, 0, BOOL::default());
        // SAFETY: out parameters for a synchronous query on the field's thread.
        let _ = unsafe { self.inner.services.TxGetVScroll(&mut min, &mut max, &mut at, &mut page, &mut on) };
        (at as f32, page as f32, max as f32)
    }
    /// Revision.
    pub fn revision(&self) -> u64 {
        self.inner.state.revision.get()
    }

    /// Opt into live type/color changes without replacing the services, text or selection.
    /// An unchanged request sends no RichEdit messages and schedules no repaint.
    pub fn set_style(&self, style: &crate::TextStyle, color: Rgba) {
        if self.inner.styled.borrow().as_ref().is_some_and(|(old, ink)| old == style && *ink == color) {
            return;
        }
        let mut format = self.inner.state.format;
        format.yHeight = (style.size * 15.0).round() as i32;
        format.crTextColor = COLORREF((color.r * 255.0) as u32 | (((color.g * 255.0) as u32) << 8) | (((color.b * 255.0) as u32) << 16));
        // GDI has no weight between these two.
        format.dwMask |= CFM_BOLD;
        format.dwEffects.0 &= !CFE_BOLD.0;
        if style.weight >= 600 {
            format.dwEffects |= CFE_BOLD;
        }
        format.szFaceName.fill(0);
        // RichEdit names the GDI face; the kit's variable-axis alias has no named GDI face.
        let family = if style.family.as_ref() == crate::VARIABLE { "Segoe UI" } else { &style.family };
        for (slot, ch) in format.szFaceName[..31].iter_mut().zip(family.encode_utf16()) { *slot = ch; }
        *self.inner.styled.borrow_mut() = Some((style.clone(), color));
        let light = crate::theme::luminance(color) > 0.4;
        if self.inner.state.light.replace(light) != light {
            self.send(WM_SYSCOLORCHANGE, WPARAM(0), LPARAM(0));
        }
        self.unrecorded(|| {
            // TxSendMessage consumes the format synchronously; RichEdit copies its contents.
            let format_ptr = LPARAM((&format as *const CHARFORMATW) as isize);
            self.send(EM_SETCHARFORMAT, WPARAM(0), format_ptr);
            self.send(EM_SETCHARFORMAT, WPARAM(SCF_ALL as usize), format_ptr);
        });
        self.inner.state.invalidate();
    }
    /// Does something undo leaves as it is: how a text looks is nothing its writer did.
    fn unrecorded(&self, what: impl FnOnce()) {
        let kept = self.document().filter(|document| {
            // SAFETY: the document belongs to this thread; resumed below.
            unsafe { document.Undo(tomSuspend.0) }.is_ok()
        });
        what();
        if let Some(document) = kept {
            // SAFETY: as above.
            let _ = unsafe { document.Undo(tomResume.0) };
        }
    }
    /// Sets rect.
    pub fn set_rect(&self, rect: Rect) {
        let rect = winrect(rect);
        if self.inner.state.rect.replace(rect) != rect {
            // SAFETY: services are alive on the creating UI thread.
            let _ = unsafe {
                self.inner
                    .services
                    .OnTxPropertyBitsChange(TXTBIT_CLIENTRECTCHANGE, TXTBIT_CLIENTRECTCHANGE)
            };
            self.inner.state.invalidate();
        }
    }
    /// Sets text.
    pub fn set_text(&self, text: &str) -> Result<()> {
        // SAFETY: valid, terminated string for the synchronous call.
        unsafe {
            self.inner.services.TxSetText(&HSTRING::from(text))?;
        }
        Ok(())
    }
    /// Text content. Every line's end is one `\n`, so places in it are RichEdit's own.
    pub fn text(&self) -> Result<String> {
        let mut value = BSTR::new();
        // SAFETY: BSTR out parameter is owned by `value` after the call.
        unsafe {
            self.inner.services.TxGetText(&mut value)?;
        }
        let mut text = value.to_string().replace("\r\n", "\n").replace(['\r', '\u{b}'], "\n");
        // Rich text always ends its last paragraph, which nobody wrote.
        if self.inner.state.rich.get() && text.ends_with('\n') {
            text.pop();
        }
        Ok(text)
    }
    /// Lets stretches of the text look different, through [`Self::document`]. Call it before the
    /// text is set. Keys that format (Ctrl+B) then do so too: give the field a filter.
    pub fn make_rich(&self) {
        self.inner.state.rich.set(true);
        // SAFETY: services are alive on the creating UI thread.
        let _ = unsafe { self.inner.services.OnTxPropertyBitsChange(TXTBIT_RICHTEXT, TXTBIT_RICHTEXT) };
    }
    /// RichEdit's own object model of the text, for its looks and places. Let go of it before the
    /// last clone of this field: RichEdit calls its host, which the field owns, on its way out.
    pub fn document(&self) -> Option<windows::Win32::UI::Controls::RichEdit::ITextDocument> {
        self.inner.services.cast().ok()
    }
    /// Keys and presses go through `filter` first; what it takes (`true`) never reaches the field.
    pub fn set_filter(&self, filter: impl Fn(&TextField, FieldInput) -> bool + 'static) {
        *self.inner.state.filter.borrow_mut() = Some(Rc::new(filter));
    }
    pub(crate) fn filtered(&self, input: FieldInput) -> bool {
        let filter = self.inner.state.filter.borrow().clone();
        let taken = filter.is_some_and(|filter| filter(self, input));
        if matches!(input, FieldInput::Key(..)) {
            self.inner.state.eaten.set(taken);
        }
        taken
    }
    /// Whether the character that follows a key belongs to a key the filter took.
    pub(crate) fn eaten(&self, unit: usize) -> bool {
        self.inner.state.eaten.take() && unit < 32
    }
    /// Sends RichEdit one of its messages.
    ///
    /// # Safety
    /// Pointers in `wparam` and `lparam` must be what the message asks for, and live through it.
    pub unsafe fn message(&self, msg: u32, wparam: usize, lparam: isize) -> isize {
        self.send(msg, WPARAM(wparam), LPARAM(lparam)).0
    }
    /// Select all text when opening an address field or renaming an item.
    pub fn select_all(&self) {
        self.send(windows::Win32::UI::Controls::EM_SETSEL, WPARAM(0), LPARAM(-1));
    }
    /// Select a UTF-16 range, matching RichEdit's character positions.
    pub fn select_range(&self, range: std::ops::Range<u32>) {
        self.send(windows::Win32::UI::Controls::EM_SETSEL, WPARAM(range.start as usize), LPARAM(range.end as isize));
    }
    #[cfg(test)]
    pub(crate) fn is_active(&self) -> bool {
        self.inner.state.active.get()
    }
    /// Asks for a drawing, also when an earlier notice went by unheard: the surface does this
    /// as it attaches a field, whose first notices may have come before it was there.
    pub fn request_redraw(&self) {
        self.inner.state.posted.set(false);
        self.inner.state.invalidate();
    }

    /// Prepare an inactive specimen for drawing; focus/capture stay disabled until `focus`.
    pub fn prepare(&self) -> Result<()> {
        self.inner.state.allow_focus.set(false);
        self.inner.state.active.set(true);
        // SAFETY: layout activation on the owning UI thread, with the field's client rect.
        unsafe { self.inner.services.OnTxInPlaceActivate(&mut self.inner.state.rect.get())?; }
        Ok(())
    }
    /// The hit with keyboard focus.
    pub fn focus(&self) {
        self.inner.state.allow_focus.set(true);
        self.inner.state.active.set(true);
        // SAFETY: the field's surface lives throughout the field's use.
        unsafe {
            let _ = SetForegroundWindow(self.inner.state.window);
            let _ = SetFocus(Some(self.inner.state.window));
            let _ = self
                .inner
                .services
                .OnTxInPlaceActivate(&mut self.inner.state.rect.get());
            let _ = self.inner.services.OnTxUIActivate();
        }
        self.send(WM_SETFOCUS, WPARAM(0), LPARAM(0));
    }
    /// Blur.
    pub fn blur(&self) {
        self.send(WM_KILLFOCUS, WPARAM(0), LPARAM(0));
        // SAFETY: paired with activation; kill every field timer as it stops receiving input.
        unsafe {
            let _ = self.inner.services.OnTxUIDeactivate();
            let _ = self.inner.services.OnTxInPlaceDeactivate();
        }
        self.inner.state.active.set(false);
        self.kill_timers();
    }
    /// Makes this an `el` field's RichEdit: keys follow `el`'s policy (a key it refuses goes to
    /// the app as `Event::Key`, Tab and Escape always), and it is a password, read-only or
    /// limited field as asked.
    pub(crate) fn set_el(&self, secure: bool, read_only: bool, max: Option<usize>) {
        let state = &self.inner.state;
        state.el.set(true);
        state.password.set(secure);
        state.read_only.set(read_only);
        state.limit.set(max.map(|m| m.min(u32::MAX as usize) as u32));
        let bits = TXTBIT_USEPASSWORD | TXTBIT_READONLY;
        let on = if secure { TXTBIT_USEPASSWORD } else { 0 } | if read_only { TXTBIT_READONLY } else { 0 };
        // SAFETY: services are alive on the creating UI thread.
        let _ = unsafe { self.inner.services.OnTxPropertyBitsChange(bits, on) };
        if let Some(max) = state.limit.get() {
            self.send(EM_EXLIMITTEXT, WPARAM(0), LPARAM(max as isize));
        }
    }
    /// Shows a `*` for every letter, for a password in a field an app made itself.
    pub fn set_password(&self, hidden: bool) {
        self.inner.state.password.set(hidden);
        let on = if hidden { TXTBIT_USEPASSWORD } else { 0 };
        // SAFETY: services are alive on the creating UI thread.
        let _ = unsafe { self.inner.services.OnTxPropertyBitsChange(TXTBIT_USEPASSWORD, on) };
        self.inner.state.invalidate();
    }
    pub(crate) fn is_el(&self) -> bool {
        self.inner.state.el.get()
    }
    /// The selection, as RichEdit's UTF-16 character positions (anchor order lost).
    pub(crate) fn selection(&self) -> std::ops::Range<u32> {
        let mut range = CHARRANGE::default();
        self.send(EM_EXGETSEL, WPARAM(0), LPARAM((&mut range as *mut CHARRANGE) as isize));
        range.cpMin.max(0) as u32..range.cpMax.max(0) as u32
    }
    pub(crate) fn invalidated(&self) {
        self.inner.state.posted.set(false);
    }
    /// Does it take several lines (notes) rather than one (search, titles)?
    pub fn multiline(&self) -> bool {
        self.inner.state.multiline && !self.wraps()
    }
    /// Makes a field created for several lines hold one, which goes on below where it is too
    /// long: Enter submits it.
    pub fn wrap_line(&self) {
        self.inner.state.wraps.set(true);
    }
    /// Tab stays the app's in a field of several lines too, as it is in one of a single line:
    /// for a form, where it goes on to the next field.
    pub fn leave_on_tab(&self) {
        self.inner.state.tab_leaves.set(true);
    }
    pub(crate) fn tab_leaves(&self) -> bool {
        !self.multiline() || self.inner.state.tab_leaves.get()
    }
    pub(crate) fn wraps(&self) -> bool {
        self.inner.state.wraps.get()
    }
    pub(crate) fn contains(&self, x: i32, y: i32) -> bool {
        let r = self.inner.state.rect.get();
        x >= r.left && x < r.right && y >= r.top && y < r.bottom
    }
    /// Raw messages are forwarded only on the owning UI thread. `lparam` must obey the
    /// corresponding Windows message's pointer/lifetime contract.
    pub(crate) fn send(&self, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        let mut result = LRESULT(0);
        // SAFETY: called synchronously from the original window procedure or with owned data.
        let _ = unsafe {
            self.inner
                .services
                .TxSendMessage(msg, wparam, lparam, &mut result)
        };
        result
    }
    pub(crate) fn timer(&self, id: usize) -> bool {
        self.inner.state.timers.borrow().contains(&id)
    }
    pub(crate) fn draw(&self, target: &ID2D1RenderTarget, rect: Rect) -> Result<()> {
        let mut bounds = RECTL {
            left: rect.left as i32,
            top: rect.top as i32,
            right: rect.right as i32,
            bottom: rect.bottom as i32,
        };
        self.inner.state.drawing.set(true);
        // SAFETY: called between BeginDraw/EndDraw, software target and bounds valid throughout.
        let result = unsafe {
            self.inner.services.TxDrawD2D(
                target,
                &mut bounds,
                std::ptr::null_mut(),
                if self.inner.state.active.get() { TXTVIEW_ACTIVE } else { TXTVIEW_INACTIVE }.0,
            )
        };
        self.inner.state.drawing.set(false);
        result?;
        Ok(())
    }
    fn kill_timers(&self) {
        for timer in self.inner.state.timers.borrow_mut().drain(..) {
            // SAFETY: timers are registered only on our own window.
            let _ = unsafe { KillTimer(Some(self.inner.state.window), timer) };
        }
    }
}
impl Drop for Inner {
    fn drop(&mut self) {
        // SAFETY: field timers must not outlive their state.
        for id in self.state.timers.borrow_mut().drain(..) {
            // SAFETY: this field registered this timer on its own surface.
            let _ = unsafe { KillTimer(Some(self.state.window), id) };
        }
    }
}
fn library() -> Result<HMODULE> {
    static DLL: OnceLock<isize> = OnceLock::new();
    let raw = *DLL.get_or_init(|| {
        // SAFETY: Windows' RichEdit DLL, retained because its COM vtables refer into it.
        unsafe { LoadLibraryW(w!("Msftedit.dll")).map_or(0, |m| m.0 as isize) }
    });
    anyhow::ensure!(raw != 0, "Msftedit.dll unavailable");
    Ok(HMODULE(raw as *mut c_void))
}
fn winrect(rect: Rect) -> RECT {
    RECT {
        left: rect.left as i32,
        top: rect.top as i32,
        right: rect.right as i32,
        bottom: rect.bottom as i32,
    }
}

impl ITextHost_Impl for Host_Impl {
    fn TxGetDC(&self) -> HDC {
        // SAFETY: synchronous host callback on the UI thread; the surface owns this HWND.
        unsafe { GetDC(Some(self.state.window)) }
    }
    fn TxReleaseDC(&self, dc: HDC) -> i32 {
        // SAFETY: synchronous host callback on the UI thread; the surface owns this HWND.
        unsafe { ReleaseDC(Some(self.state.window), dc) }
    }
    fn TxShowScrollBar(&self, _: i32, _: BOOL) -> BOOL {
        true.into()
    }
    fn TxEnableScrollBar(&self, _: SCROLLBAR_CONSTANTS, _: i32) -> BOOL {
        true.into()
    }
    fn TxSetScrollRange(&self, _: i32, _: i32, _: i32, _: BOOL) -> BOOL {
        true.into()
    }
    fn TxSetScrollPos(&self, _: i32, _: i32, _: BOOL) -> BOOL {
        true.into()
    }
    fn TxInvalidateRect(&self, _: *mut RECT, _: BOOL) {
        self.state.invalidate();
    }
    fn TxViewChange(&self, _: BOOL) {
        self.state.invalidate();
    }
    fn TxCreateCaret(&self, bitmap: HBITMAP, width: i32, height: i32) -> BOOL {
        let (x, y, _, _) = self.state.caret.get();
        self.state.caret.set((x, y, width, height));
        // SAFETY: synchronous host callback on the UI thread; the surface owns this HWND.
        unsafe {
            CreateCaret(self.state.window, Some(bitmap), width, height)
                .is_ok()
                .into()
        }
    }
    fn TxShowCaret(&self, show: BOOL) -> BOOL {
        if self.state.caret_shown.replace(show.as_bool()) != show.as_bool() {
            self.state.invalidate();
        }
        // SAFETY: synchronous host callback on the UI thread; the surface owns this HWND.
        unsafe {
            if show.as_bool() {
                ShowCaret(Some(self.state.window))
            } else {
                HideCaret(Some(self.state.window))
            }
            .is_ok()
            .into()
        }
    }
    fn TxSetCaretPos(&self, x: i32, y: i32) -> BOOL {
        let (_, _, w, h) = self.state.caret.get();
        if self.state.caret.replace((x, y, w, h)) != (x, y, w, h) {
            self.state.invalidate();
        }
        // SAFETY: synchronous host callback on the UI thread; the surface owns this HWND.
        unsafe { SetCaretPos(x, y).is_ok().into() }
    }
    fn TxSetTimer(&self, id: u32, timeout: u32) -> BOOL {
        let id = TIMER_BASE + id as usize;
        if !self.state.timers.borrow().contains(&id) {
            self.state.timers.borrow_mut().push(id);
        }
        // SAFETY: synchronous host callback on the UI thread; the surface owns this HWND.
        unsafe { (SetTimer(Some(self.state.window), id, timeout, None) != 0).into() }
    }
    fn TxKillTimer(&self, id: u32) {
        let id = TIMER_BASE + id as usize;
        self.state.timers.borrow_mut().retain(|t| *t != id);
        // SAFETY: synchronous host callback on the UI thread; the surface owns this HWND.
        unsafe {
            let _ = KillTimer(Some(self.state.window), id);
        }
    }
    fn TxScrollWindowEx(
        &self,
        _: i32,
        _: i32,
        _: *mut RECT,
        _: *mut RECT,
        _: HRGN,
        _: *mut RECT,
        _: SCROLL_WINDOW_FLAGS,
    ) {
        self.state.invalidate();
    }
    fn TxSetCapture(&self, capture: BOOL) {
        if !self.state.allow_focus.get() { return; }
        // SAFETY: synchronous host callback on the UI thread; the surface owns this HWND.
        unsafe {
            if capture.as_bool() {
                SetCapture(self.state.window);
            } else {
                let _ = ReleaseCapture();
            }
        }
    }
    fn TxSetFocus(&self) {
        if !self.state.allow_focus.get() { return; }
        // SAFETY: synchronous host callback on the UI thread; the surface owns this HWND.
        unsafe {
            let _ = SetFocus(Some(self.state.window));
        }
    }
    fn TxSetCursor(&self, cursor: HCURSOR, _: BOOL) {
        // SAFETY: synchronous host callback on the UI thread; the surface owns this HWND.
        unsafe {
            SetCursor(Some(cursor));
        }
    }
    fn TxScreenToClient(&self, p: *mut POINT) -> BOOL {
        // SAFETY: RichEdit supplies a valid in/out POINT for this synchronous callback.
        unsafe { ScreenToClient(self.state.window, p) }
    }
    fn TxClientToScreen(&self, p: *mut POINT) -> BOOL {
        // SAFETY: RichEdit supplies a valid in/out POINT for this synchronous callback.
        unsafe { ClientToScreen(self.state.window, p) }
    }
    fn TxActivate(&self, old: *mut i32) -> windows::core::Result<()> {
        // SAFETY: RichEdit supplies valid output pointers for the duration of this callback.
        unsafe {
            if !old.is_null() {
                *old = 0;
            }
        }
        Ok(())
    }
    fn TxDeactivate(&self, _: i32) -> windows::core::Result<()> {
        Ok(())
    }
    fn TxGetClientRect(&self, out: *mut RECT) -> windows::core::Result<()> {
        // SAFETY: RichEdit supplies valid output pointers for the duration of this callback.
        unsafe {
            *out = self.state.rect.get();
        }
        Ok(())
    }
    fn TxGetViewInset(&self, out: *mut RECT) -> windows::core::Result<()> {
        // SAFETY: RichEdit supplies valid output pointers for the duration of this callback.
        unsafe {
            *out = RECT::default();
        }
        Ok(())
    }
    fn TxGetCharFormat(&self, out: *const *const CHARFORMATW) -> windows::core::Result<()> {
        // SAFETY: RichEdit supplies valid output pointers for the duration of this callback.
        unsafe {
            *(out as *mut *const CHARFORMATW) = &self.state.format;
        }
        Ok(())
    }
    fn TxGetParaFormat(&self, out: *const *const PARAFORMAT) -> windows::core::Result<()> {
        // SAFETY: RichEdit supplies valid output pointers for the duration of this callback.
        unsafe {
            *(out as *mut *const PARAFORMAT) = &self.state.paragraph;
        }
        Ok(())
    }
    fn TxGetSysColor(&self, index: SYS_COLOR_INDEX) -> COLORREF {
        // A selection is the highlight mixed into the window's colour, which is Windows' and not
        // what this field stands on: chosen light letters were on light blue.
        if index == COLOR_WINDOW {
            return COLORREF(if self.state.light.get() { DARK } else { 0xffffff });
        }
        // SAFETY: a read-only query of a system colour index supplied by RichEdit.
        let color = unsafe { GetSysColor(index) };
        // Light letters need the highlight a little darker than Windows has it.
        if index == COLOR_HIGHLIGHT && self.state.light.get() {
            let part = |shift: u32| ((color >> shift & 255) * 7 + (DARK >> shift & 255) * 3) / 10 << shift;
            return COLORREF(part(0) | part(8) | part(16));
        }
        COLORREF(color)
    }
    fn TxGetBackStyle(&self, out: *mut TXTBACKSTYLE) -> windows::core::Result<()> {
        // SAFETY: RichEdit supplies valid output pointers for the duration of this callback.
        unsafe {
            *out = TXTBACK_TRANSPARENT;
        }
        Ok(())
    }
    fn TxGetMaxLength(&self, out: *mut u32) -> windows::core::Result<()> {
        // SAFETY: RichEdit supplies valid output pointers for the duration of this callback.
        unsafe {
            *out = self.state.limit.get().unwrap_or(if self.state.multiline { 500_000 } else { 4096 });
        }
        Ok(())
    }
    fn TxGetScrollBars(&self, out: *mut u32) -> windows::core::Result<()> {
        // SAFETY: RichEdit supplies valid output pointers for the duration of this callback.
        unsafe {
            *out = if self.state.multiline {
                WS_VSCROLL.0 | ES_AUTOVSCROLL as u32
            } else {
                0
            };
        }
        Ok(())
    }
    fn TxGetPasswordChar(&self) -> windows::core::Result<i8> {
        Ok(if self.state.password.get() { b'*' as i8 } else { 0 })
    }
    fn TxGetAcceleratorPos(&self, out: *mut i32) -> windows::core::Result<()> {
        // SAFETY: RichEdit supplies valid output pointers for the duration of this callback.
        unsafe {
            *out = -1;
        }
        Ok(())
    }
    fn TxGetExtent(&self, out: *mut SIZE) -> windows::core::Result<()> {
        let r = self.state.rect.get();
        // SAFETY: RichEdit supplies valid output pointers for the duration of this callback.
        unsafe {
            *out = SIZE {
                cx: (r.right - r.left) * 2540 / 96,
                cy: (r.bottom - r.top) * 2540 / 96,
            };
        }
        Ok(())
    }
    fn OnTxCharFormatChange(&self, _: *const CHARFORMATW) -> windows::core::Result<()> {
        self.state.invalidate();
        Ok(())
    }
    fn OnTxParaFormatChange(&self, _: *const PARAFORMAT) -> windows::core::Result<()> {
        self.state.invalidate();
        Ok(())
    }
    fn TxGetPropertyBits(&self, mask: u32, out: *mut u32) -> windows::core::Result<()> {
        // SAFETY: RichEdit supplies valid output pointers for the duration of this callback.
        unsafe {
            *out = mask
                & (TXTBIT_D2DDWRITE
                    | TXTBIT_WORDWRAP
                    | TXTBIT_ALLOWBEEP
                    | if self.state.password.get() { TXTBIT_USEPASSWORD } else { 0 }
                    | if self.state.read_only.get() { TXTBIT_READONLY } else { 0 }
                    | if self.state.rich.get() { TXTBIT_RICHTEXT } else { 0 }
                    | if self.state.multiline {
                        TXTBIT_MULTILINE
                    } else {
                        0
                    });
        }
        Ok(())
    }
    fn TxNotify(&self, code: u32, _: *mut c_void) -> windows::core::Result<()> {
        if code == EN_CHANGE || code == EN_SELCHANGE {
            self.state.invalidate();
        }
        Ok(())
    }
    fn TxImmGetContext(&self) -> HIMC {
        // SAFETY: synchronous host callback on the UI thread; the surface owns this HWND.
        unsafe { ImmGetContext(self.state.window) }
    }
    fn TxImmReleaseContext(&self, context: HIMC) {
        // SAFETY: synchronous host callback on the UI thread; the surface owns this HWND.
        unsafe {
            let _ = ImmReleaseContext(self.state.window, context);
        }
    }
    fn TxGetSelectionBarWidth(&self, out: *mut i32) -> windows::core::Result<()> {
        // SAFETY: RichEdit supplies valid output pointers for the duration of this callback.
        unsafe {
            *out = 0;
        }
        Ok(())
    }
}

impl ITextHost2_Impl for Host_Impl {
    fn TxIsDoubleClickPending(&self) -> BOOL {
        false.into()
    }
    fn TxGetWindow(&self, out: *mut HWND) -> windows::core::Result<()> {
        // SAFETY: RichEdit supplies valid output pointers for the duration of this callback.
        unsafe {
            *out = self.state.window;
        }
        Ok(())
    }
    fn TxSetForegroundWindow(&self) -> windows::core::Result<()> {
        // SAFETY: synchronous host callback on the UI thread; the surface owns this HWND.
        unsafe {
            let _ = SetForegroundWindow(GetAncestor(self.state.window, GA_ROOT));
        }
        Ok(())
    }
    fn TxGetPalette(&self) -> HPALETTE {
        HPALETTE::default()
    }
    fn TxGetEastAsianFlags(&self, out: *mut i32) -> windows::core::Result<()> {
        // SAFETY: RichEdit supplies valid output pointers for the duration of this callback.
        unsafe {
            *out = 0;
        }
        Ok(())
    }
    fn TxSetCursor2(&self, cursor: HCURSOR, _: BOOL) -> HCURSOR {
        // SAFETY: synchronous host callback on the UI thread; the surface owns this HWND.
        unsafe { SetCursor(Some(cursor)) }
    }
    fn TxFreeTextServicesNotification(&self) {}
    fn TxGetEditStyle(&self, _: u32, out: *mut u32) -> windows::core::Result<()> {
        // SAFETY: RichEdit supplies valid output pointers for the duration of this callback.
        unsafe {
            *out = SES_USECTF | SES_CTFALLOWEMBED;
        }
        Ok(())
    }
    fn TxGetWindowStyles(&self, style: *mut u32, ex: *mut u32) -> windows::core::Result<()> {
        // SAFETY: RichEdit supplies valid output pointers for the duration of this callback.
        unsafe {
            *style = if self.state.multiline {
                ES_MULTILINE as u32 | ES_AUTOVSCROLL as u32
            } else {
                ES_AUTOHSCROLL as u32
            };
            *ex = 0;
        }
        Ok(())
    }
    fn TxShowDropCaret(&self, _: BOOL, _: HDC, _: *mut RECT) -> windows::core::Result<()> {
        Ok(())
    }
    /// Its window lost the keys.
    fn TxDestroyCaret(&self) -> windows::core::Result<()> {
        if self.state.caret_shown.replace(false) {
            self.state.invalidate();
        }
        // SAFETY: synchronous host callback on the UI thread; the surface owns this HWND.
        unsafe { DestroyCaret() }
    }
    fn TxGetHorzExtent(&self, out: *mut i32) -> windows::core::Result<()> {
        // SAFETY: RichEdit supplies valid output pointers for the duration of this callback.
        unsafe {
            *out = 0;
        }
        Ok(())
    }
}

impl crate::platform::TextInput for TextField {
    fn text(&self) -> Result<String> { self.text() }
    fn set_text(&self, text: &str) -> Result<()> { self.set_text(text) }
    fn focus(&self) { self.focus() }
    fn blur(&self) { self.blur() }
    fn caret(&self) -> Option<Rect> { self.caret() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{DisplayList, Kind, Op, Role, Surface, Ui, render};
    use windows::Win32::UI::Controls::{EM_SETSEL, EM_UNDO};

    #[test]
    fn live_type_changes_preserve_text_selection_and_settle_after_one_request() {
        let surface = Surface::new(Kind::Popup {activate:false}, "Live type test", Role::TextInput).unwrap();
        let field = TextField::new(surface.hwnd(), Rect::new(0.0,0.0,300.0,80.0), false, 14.0, Rgba::HIT).unwrap();
        field.set_text("Keep this text").unwrap();
        field.prepare().unwrap();
        field.select_range(2..6);
        let style = crate::TextStyle::new("Consolas", 24.0);
        field.set_style(&style, Rgba::rgb8([255;3],1.0));
        assert_eq!(field.text().unwrap(), "Keep this text");
        let mut range = CHARRANGE::default();
        field.send(EM_EXGETSEL, WPARAM(0), LPARAM((&mut range as *mut CHARRANGE) as isize));
        assert_eq!((range.cpMin,range.cpMax), (2,6));
        let mut format = CHARFORMATW {cbSize:size_of::<CHARFORMATW>() as u32,..Default::default()};
        field.send(EM_GETCHARFORMAT, WPARAM(0), LPARAM((&mut format as *mut CHARFORMATW) as isize));
        let end = format.szFaceName.iter().position(|c|*c==0).unwrap_or(32);
        assert_eq!(String::from_utf16_lossy(&format.szFaceName[..end]), "Consolas");
        assert_eq!(format.yHeight, 360);
        let mut ui = Ui::new().unwrap();
        let list = DisplayList {ops:vec![Op::TextField {rect:Rect::new(0.0,0.0,300.0,80.0),field:field.clone(),revision:field.revision()}],..Default::default()};
        let image = render(&mut ui,&list,300,80).unwrap();
        assert!(image.pixels.as_chunks::<4>().0.iter().any(|px|px[3]>1), "an inactive field paints real glyphs without taking focus");
        let revision = field.revision();
        field.set_style(&style, Rgba::rgb8([255;3],1.0));
        assert_eq!(field.revision(), revision, "no recurring restyle invalidations");
    }

    #[test]
    fn a_rich_field_dresses_a_stretch_and_its_filter_comes_first() {
        let surface = Surface::new(Kind::Popup { activate: false }, "Rich field test", Role::TextInput).unwrap();
        let field = TextField::new(surface.hwnd(), Rect::new(0.0, 0.0, 300.0, 80.0), true, 14.0, Rgba::HIT).unwrap();
        field.make_rich();
        field.set_text("plain bold").unwrap();
        let document = field.document().unwrap();
        // SAFETY: the document belongs to this thread's field.
        unsafe {
            document.Range(6, 10).unwrap().GetFont().unwrap().SetBold(tomTrue.0).unwrap();
            assert_eq!(document.Range(6, 7).unwrap().GetFont().unwrap().GetBold().unwrap(), tomTrue.0);
            assert_eq!(document.Range(0, 1).unwrap().GetFont().unwrap().GetBold().unwrap(), tomFalse.0);
        }
        field.set_filter(|_, input| matches!(input, FieldInput::Key(0x42, mods) if mods.ctrl));
        let ctrl = crate::el::Modifiers { ctrl: true, ..Default::default() };
        assert!(field.filtered(FieldInput::Key(0x42, ctrl)));
        assert!(field.eaten(2), "Ctrl+B's own character");
        assert!(!field.filtered(FieldInput::Key(0x42, Default::default())));
        assert!(!field.eaten(2));
        field.prepare().unwrap();
        field.set_text(&"line\r".repeat(40)).unwrap();
        let (at, page, whole) = field.scrolled();
        field.set_text("one\ntwo").unwrap();
        assert_eq!(field.text().unwrap(), "one\ntwo");
        assert!(at == 0.0 && page > 0.0 && whole > page, "{at} {page} {whole}");
    }

    #[test]
    fn a_long_text_follows_its_caret_and_an_emptied_one_is_empty() {
        let surface = Surface::new(Kind::Popup { activate: false }, "Caret test", Role::TextInput).unwrap();
        for (multiline, rich) in [(true, true), (true, false), (false, false)] {
            let rect = Rect::new(0.0, 0.0, 120.0, if multiline { 80.0 } else { 20.0 });
            let field = TextField::new(surface.hwnd(), rect, multiline, 14.0, Rgba::HIT).unwrap();
            if rich {
                field.make_rich();
            }
            field.prepare().unwrap();
            field.send(WM_SETFOCUS, WPARAM(0), LPARAM(0));
            for c in "line after line of it ".repeat(6).chars() {
                let key = if multiline && c == ' ' { 13 } else { c as usize };
                if key == 13 {
                    field.send(WM_KEYDOWN, WPARAM(key), LPARAM(1));
                }
                field.send(WM_CHAR, WPARAM(key), LPARAM(1));
            }
            let caret = field.caret().unwrap();
            assert!(rect.contains(caret.center()), "multiline {multiline}, rich {rich}: {caret:?}");
            field.send(WM_KILLFOCUS, WPARAM(0), LPARAM(0));
            assert!(field.caret().is_none(), "the keys are elsewhere: multiline {multiline}, rich {rich}");
            field.send(WM_SETFOCUS, WPARAM(0), LPARAM(0));
            assert!(field.caret().is_some(), "and back: multiline {multiline}, rich {rich}");
            field.select_all();
            field.send(WM_KEYDOWN, WPARAM(0x2e), LPARAM(1));
            assert_eq!(field.text().unwrap(), "", "multiline {multiline}, rich {rich}");
        }
    }

    #[test]
    fn words_stay_in_a_field_without_the_keys() {
        let mut ui = Ui::new().unwrap();
        let surface = Surface::new(Kind::Popup { activate: false }, "Words test", Role::TextInput).unwrap();
        let rect = Rect::new(0.0, 0.0, 120.0, 30.0);
        let field = TextField::new(surface.hwnd(), rect, false, 18.0, Rgba::rgb8([255; 3], 1.0)).unwrap();
        let mut ink = |field: &TextField| -> u32 {
            let ops = vec![Op::TextField { rect, field: field.clone(), revision: field.revision() }];
            let image = render(&mut ui, &DisplayList { ops, ..Default::default() }, 120, 30).unwrap();
            image.pixels.as_chunks::<4>().0.iter().map(|p| u32::from(p[3])).sum()
        };
        assert_eq!(ink(&field), 0);
        field.set_text("words").unwrap();
        let never = ink(&field);
        field.prepare().unwrap();
        let with = ink(&field);
        field.blur();
        let after = ink(&field);
        assert!(with > 0 && never == with && after == with, "never {never}, with {with}, after {after}");
    }

    #[test]
    fn chosen_text_can_be_read_in_light_and_dark_letters() {
        let mut ui = Ui::new().unwrap();
        let surface = Surface::new(Kind::Popup { activate: false }, "Selection test", Role::TextInput).unwrap();
        for ink in [Rgba::rgb8([245; 3], 1.0), Rgba::rgb8([20; 3], 1.0)] {
            let rect = Rect::new(0.0, 0.0, 200.0, 30.0);
            let field = TextField::new(surface.hwnd(), rect, false, 14.0, ink).unwrap();
            field.set_text("          some").unwrap();
            field.set_style(&crate::TextStyle::new("Segoe UI", 18.0), ink);
            field.prepare().unwrap();
            field.select_all();
            let list = DisplayList {
                ops: vec![Op::TextField { rect, field: field.clone(), revision: field.revision() }],
                ..Default::default()
            };
            let image = render(&mut ui, &list, 200, 30).unwrap();
            // Under the spaces: only the selection. Bytes are premultiplied BGRA.
            let at = (12 * 200 + 10) * 4;
            let [b, g, r, a] = image.pixels[at..at + 4] else { unreachable!() };
            assert!(a > 200, "the selection is drawn: {a}");
            let behind = Rgba::rgb8([r, g, b], 1.0);
            let contrast = crate::theme::contrast(ink, behind);
            assert!(contrast >= 4.5, "{contrast} between {ink:?} and {behind:?}");
        }
    }

    #[test]
    fn rich_edit_draws_bidi_cjk_selection_and_undo_on_the_software_target() {
        let mut ui = Ui::new().unwrap();
        let surface = Surface::new(
            Kind::Popup { activate: true },
            "Text field test",
            Role::TextInput,
        )
        .unwrap();
        let rect = Rect::new(8.0, 8.0, 300.0, 140.0);
        let field = TextField::new(
            surface.hwnd(),
            rect,
            true,
            18.0,
            Rgba::new(1.0, 1.0, 1.0, 1.0),
        )
        .unwrap();
        field.set_text("مرحبا بالعالم\n日本語 中文 한국어").unwrap();
        assert!(field.text().unwrap().contains("مرحبا بالعالم"));
        assert!(field.text().unwrap().contains("日本語 中文 한국어"));
        field.focus();
        field.send(EM_SETSEL, WPARAM(0), LPARAM(0));
        field.send(WM_CHAR, WPARAM('X' as usize), LPARAM(1));
        assert!(field.text().unwrap().starts_with('X'));
        field.send(EM_UNDO, WPARAM(0), LPARAM(0));
        assert!(
            !field.text().unwrap().starts_with('X'),
            "native RichEdit undo"
        );
        field.send(EM_SETSEL, WPARAM(0), LPARAM(5));
        let list = DisplayList {
            ops: vec![
                Op::Fill {
                    rect: Rect::new(0.0, 0.0, 320.0, 160.0),
                    radius: 0.0,
                    color: Rgba::HIT,
                },
                Op::TextField {
                    rect,
                    field: field.clone(),
                    revision: field.revision(),
                },
            ],
            ..Default::default()
        };
        let revision = field.revision();
        let image = render(&mut ui, &list, 320, 160).unwrap();
        assert_eq!(
            field.revision(),
            revision,
            "painting must not schedule itself again"
        );
        assert!(
            image
                .pixels
                .as_chunks::<4>()
                .0
                .iter()
                .filter(|px| px[3] > 1)
                .count()
                > 100,
            "TxDrawD2D paints real glyphs/selection"
        );
        field.blur();
    }
}

