//! Says when the next picture is due.
//!
//! The display shows a new picture at fixed times. Pictures look smooth when each of them stays for the same number of
//! these times, so the wanted speed is rounded to the nearest one with which that works.

use std::ffi::c_void;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Graphics::Dwm::{DWM_TIMING_INFO, DwmGetCompositionTimingInfo};
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::Threading::{
    CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, CancelWaitableTimer, CreateWaitableTimerExW, SetWaitableTimer,
    TIMER_ALL_ACCESS,
};
use windows::core::{Owned, PCWSTR};

pub struct Pace {
    timer: Owned<HANDLE>,
    /// The number of ticks between two pictures.
    interval: i64,
    /// The number of ticks between two pictures of the display.
    refresh: i64,
    frequency: i64,
    /// When the last picture was due.
    last: i64,
}

impl Pace {
    /// `fps` is the number of pictures in a second that is wanted, and `refresh` the one of the display.
    pub fn new(fps: f64, refresh: f64) -> windows::core::Result<Self> {
        let mut frequency = 0;
        let timer = unsafe {
            QueryPerformanceFrequency(&mut frequency)?;
            // Very old versions of Windows 10 do not know timers that are this exact.
            let exact = CREATE_WAITABLE_TIMER_HIGH_RESOLUTION;
            CreateWaitableTimerExW(None, PCWSTR::null(), exact, TIMER_ALL_ACCESS.0)
                .or_else(|_| CreateWaitableTimerExW(None, PCWSTR::null(), 0, TIMER_ALL_ACCESS.0))?
        };
        let mut pace = Self { timer: unsafe { Owned::new(timer) }, interval: 0, refresh: 0, frequency, last: now() };
        pace.set_speed(fps, refresh);
        Ok(pace)
    }

    pub fn set_speed(&mut self, fps: f64, refresh: f64) {
        self.refresh = (self.frequency as f64 / refresh.max(1.0)) as i64;
        self.interval = self.refresh * steps(fps, refresh);
    }

    /// What gets ready when the time has come.
    pub fn timer(&self) -> HANDLE {
        *self.timer
    }

    /// Sets the timer for the next picture. Says how many seconds there are between the last one and now. `interval` has
    /// the seconds to the next one if the usual ones are not right.
    pub fn next(&mut self, interval: Option<f64>) -> f32 {
        let now = now();
        let passed = (now - self.last) as f32 / self.frequency as f32;
        self.last = now;
        let mut timing = DWM_TIMING_INFO { cbSize: size_of::<DWM_TIMING_INFO>() as u32, ..Default::default() };
        let start = match unsafe { DwmGetCompositionTimingInfo(Default::default(), &mut timing) } {
            Ok(()) => timing.qpcVBlank as i64,
            Err(_) => now,
        };
        let interval = interval.map_or(self.interval, |seconds| (seconds * self.frequency as f64) as i64);
        self.wait(due(now, start, interval, self.refresh) - now);
        passed
    }

    /// Forgets the time since the last picture, for going on after a break.
    pub fn start(&mut self) {
        self.last = now();
        self.wait(0);
    }

    fn wait(&self, ticks: i64) {
        // The timer counts in steps of 100 nanoseconds, and negative times are relative.
        let time = -(ticks.max(0) as i128 * 10_000_000 / self.frequency as i128) as i64;
        _ = unsafe { SetWaitableTimer(*self.timer, &time, 0, None, None::<*const c_void>, false) };
    }

    pub fn stop(&self) {
        _ = unsafe { CancelWaitableTimer(*self.timer) };
    }
}

fn now() -> i64 {
    let mut now = 0;
    _ = unsafe { QueryPerformanceCounter(&mut now) };
    now
}

/// For how many pictures of the display each picture of the wallpaper stays.
fn steps(fps: f64, refresh: f64) -> i64 {
    (refresh / fps.max(1.0)).round().max(1.0) as i64
}

/// The time at which work on the next picture starts: a little after the display begins with a new one. `start` is the
/// last time that it did so.
fn due(now: i64, start: i64, interval: i64, refresh: i64) -> i64 {
    // The work starts a bit later than the picture, so that it is certain which one it belongs to.
    let (start, passed) = (start + refresh / 16, now - start - refresh / 16);
    // A picture that was late does not make the next ones late too.
    let whole = ((passed + interval) as f64 / refresh as f64).round() as i64;
    start + whole.max(passed.div_euclid(refresh) + 1) * refresh
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fits_the_display() {
        assert_eq!([steps(30.0, 240.0), steps(60.0, 59.94), steps(144.0, 60.0), steps(25.0, 60.0)], [8, 1, 1, 2]);
        let (refresh, start) = (1000, 5000);
        assert_eq!(due(5100, start, 2000, refresh), 7062);
        assert_eq!(due(5400, start, 2000, refresh), 7062);
        assert_eq!(due(5600, start, 2000, refresh), 8062);
        // The last known start can also be in the future.
        assert_eq!(due(4900, start, 2000, refresh), 7062);
        // The next picture is the earliest one, but never the one that is shown now.
        assert_eq!(due(5100, start, 0, refresh), 6062);
        assert_eq!(due(5900, start, 0, refresh), 6062);
    }
}
