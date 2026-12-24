use anyhow::{Context, Result};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND};
use windows::Win32::Graphics::Dwm::{DWM_TIMING_INFO, DwmGetCompositionTimingInfo};
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::Threading::{
    CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, CancelWaitableTimer, CreateWaitableTimerExW,
    SetWaitableTimerEx, TIMER_ALL_ACCESS,
};

/// Wakes the UI loop once per display frame while something moves, and never otherwise. Wait
/// on [`handle`](Self::handle) with the window messages; call [`schedule`](Self::schedule)
/// after each pass of the loop. It wakes right after the display refreshed, however long the last
/// frame took to draw, so that every refresh shows a new position and none is skipped.
pub struct Ticker {
    timer: HANDLE,
    frame: Duration,
    /// When the armed tick is due; a due time in the past has fired.
    due: Option<Instant>,
}

impl Ticker {
    /// Creates a new instance.
    pub fn new() -> Result<Self> {
        // SAFETY: creates an unnamed timer owned by this struct.
        let timer = unsafe {
            CreateWaitableTimerExW(
                None,
                None,
                CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                TIMER_ALL_ACCESS.0,
            )
        }
        .context("high-resolution waitable timer")?;
        Ok(Self {
            timer,
            frame: display_frame(),
            due: None,
        })
    }

    /// Signalled when a frame is due (an auto-reset timer: a satisfied wait resets it).
    pub fn handle(&self) -> HANDLE {
        self.timer
    }

    /// While `moving`, makes sure a tick is pending (after the display's next refresh, unless one
    /// already is: extra loop passes never push it back); otherwise disarms the timer.
    pub fn schedule(&mut self, moving: bool) {
        let now = Instant::now();
        // SAFETY: our own timer; the due time is a local.
        unsafe {
            if moving {
                if self.due.is_some_and(|due| due > now) {
                    return;
                }
                let wait = until_refresh().unwrap_or(self.frame);
                // Negative: relative, in 100 ns units.
                let relative = -(wait.as_nanos() as i64 / 100);
                let armed = SetWaitableTimerEx(self.timer, &relative, 0, None, None, None, 0);
                self.due = armed.is_ok().then_some(now + wait);
            } else if self.due.take().is_some() {
                let _ = CancelWaitableTimer(self.timer);
            }
        }
    }

    /// Is a tick pending (or just fired and not yet followed by `schedule`)?
    pub fn armed(&self) -> bool {
        self.due.is_some()
    }
}

impl Drop for Ticker {
    fn drop(&mut self) {
        // SAFETY: our own handle, closed once.
        let _ = unsafe { CloseHandle(self.timer) };
    }
}

fn composition() -> Option<DWM_TIMING_INFO> {
    let mut timing = DWM_TIMING_INFO {
        cbSize: size_of::<DWM_TIMING_INFO>() as u32,
        ..Default::default()
    };
    // SAFETY: the out struct is a valid local with its size set.
    unsafe { DwmGetCompositionTimingInfo(HWND::default(), &mut timing) }
        .ok()
        .map(|()| timing)
}

/// One refresh of the display, from DWM (60 Hz when it can't say).
pub fn display_frame() -> Duration {
    composition()
        .map(|timing| timing.rateRefresh)
        .filter(|rate| rate.uiNumerator > 0 && rate.uiDenominator > 0)
        .map_or(Duration::from_secs_f64(1.0 / 60.0), |rate| {
            Duration::from_secs_f64(f64::from(rate.uiDenominator) / f64::from(rate.uiNumerator))
        })
}

/// A timer may fire this much early or late; past it, the refresh has happened for certain.
const AFTER_REFRESH: Duration = Duration::from_micros(500);

/// How long from now until just after the display's next refresh.
fn until_refresh() -> Option<Duration> {
    let timing = composition()?;
    let (mut now, mut per_second) = (0, 0);
    // SAFETY: both write to locals, and never fail on a Windows that DWM runs on.
    unsafe {
        QueryPerformanceCounter(&mut now).ok()?;
        QueryPerformanceFrequency(&mut per_second).ok()?;
    }
    let ticks = to_next(now, timing.qpcVBlank as i64, timing.qpcRefreshPeriod as i64)?;
    Some(Duration::from_secs_f64(ticks as f64 / per_second as f64) + AFTER_REFRESH)
}

/// The ticks from `now` to the next of the refreshes that come every `period` and once at `seen`,
/// which may lie ahead.
fn to_next(now: i64, seen: i64, period: i64) -> Option<i64> {
    (period > 0).then(|| period - (now - seen).rem_euclid(period))
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Foundation::{WAIT_OBJECT_0, WAIT_TIMEOUT};
    use windows::Win32::System::Threading::WaitForSingleObject;
    #[test]
    fn a_frame_starts_at_the_next_refresh_however_long_the_last_one_took() {
        for (now, wait) in [(1000, 100), (1001, 99), (1099, 1), (1250, 50), (930, 70)] {
            assert_eq!(to_next(now, 1000, 100), Some(wait), "at {now}");
        }
        assert_eq!(to_next(5, 0, 0), None, "DWM knows no rate");
    }
    #[test]
    fn the_ticker_fires_only_while_armed() {
        let mut ticker = Ticker::new().unwrap();
        ticker.schedule(true);
        assert!(ticker.armed());
        // SAFETY: waits on our own timer.
        assert_eq!(
            // SAFETY: the ticker owns this valid timer handle throughout the bounded wait.
            unsafe { WaitForSingleObject(ticker.handle(), 200) },
            WAIT_OBJECT_0
        );
        ticker.schedule(true);
        ticker.schedule(false);
        assert!(!ticker.armed());
        // SAFETY: as above.
        assert_eq!(
            // SAFETY: the disarmed ticker still owns this valid handle throughout the wait.
            unsafe { WaitForSingleObject(ticker.handle(), 100) },
            WAIT_TIMEOUT
        );
    }
}
