//! The computer's clock as people read it: date, weekday and time of day where the computer is,
//! daylight saving included. The standard library knows UTC only.
//!
//! One of the crate's `unsafe` modules: the system's call for it.
#![cfg_attr(any(windows, unix), allow(unsafe_code))]

/// A moment by the local clock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocalTime {
    pub year: i32,
    /// 1 to 12.
    pub month: u32,
    /// 1 to 31.
    pub day: u32,
    /// 1 for Monday to 7 for Sunday.
    pub weekday: u32,
    /// 0 to 23.
    pub hour: u32,
    pub minute: u32,
    /// 0 to 59; a leap second counts as 59.
    pub second: u32,
}

/// The local time now. `None` where the system does not say.
#[cfg(windows)]
pub fn now() -> Option<LocalTime> {
    use windows_sys::Win32::Foundation::SYSTEMTIME;
    use windows_sys::Win32::System::SystemInformation::GetLocalTime;
    let mut t = SYSTEMTIME {
        wYear: 0,
        wMonth: 0,
        wDayOfWeek: 0,
        wDay: 0,
        wHour: 0,
        wMinute: 0,
        wSecond: 0,
        wMilliseconds: 0,
    };
    // SAFETY: the call fills in the struct it is given and keeps nothing. It cannot fail.
    unsafe { GetLocalTime(&raw mut t) };
    Some(LocalTime {
        year: i32::from(t.wYear),
        month: u32::from(t.wMonth),
        day: u32::from(t.wDay),
        weekday: weekday(u32::from(t.wDayOfWeek)),
        hour: u32::from(t.wHour),
        minute: u32::from(t.wMinute),
        second: u32::from(t.wSecond).min(59),
    })
}

/// The local time now. `None` where the system does not say.
#[cfg(unix)]
pub fn now() -> Option<LocalTime> {
    let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok()?;
    let seconds = libc::time_t::try_from(since.as_secs()).ok()?;
    let mut t = std::mem::MaybeUninit::<libc::tm>::zeroed();
    // SAFETY: both pointers are valid for the call, which keeps neither. All zeros is a valid
    // `tm` (numbers and a pointer), so it may be read whatever the call did.
    let t = unsafe {
        if libc::localtime_r(&raw const seconds, t.as_mut_ptr()).is_null() {
            return None;
        }
        t.assume_init()
    };
    let number = |n: libc::c_int| u32::try_from(n).ok();
    Some(LocalTime {
        year: t.tm_year.checked_add(1900)?,
        month: number(t.tm_mon)? + 1,
        day: number(t.tm_mday)?,
        weekday: weekday(number(t.tm_wday)?),
        hour: number(t.tm_hour)?,
        minute: number(t.tm_min)?,
        second: number(t.tm_sec)?.min(59),
    })
}

/// The local time now. `None` where the system does not say.
#[cfg(not(any(windows, unix)))]
pub fn now() -> Option<LocalTime> {
    None
}

/// The systems count from Sunday, 0.
#[cfg(any(windows, unix))]
fn weekday(from_sunday: u32) -> u32 {
    if from_sunday == 0 { 7 } else { from_sunday }
}

#[cfg(all(test, any(windows, unix)))]
mod tests {
    use super::*;

    /// Days since 1970-01-01, a Thursday.
    fn days(t: &LocalTime) -> i64 {
        let leap = |y: i32| (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
        let length = |m: u32| match m {
            2 if leap(t.year) => 29,
            2 => 28,
            4 | 6 | 9 | 11 => 30,
            _ => 31,
        };
        let years: i64 = (1970..t.year).map(|y| if leap(y) { 366 } else { 365 }).sum();
        years + (1..t.month).map(length).sum::<i64>() + i64::from(t.day) - 1
    }

    #[test]
    fn local_time_fits_utc_and_its_own_weekday() {
        let t = now().unwrap();
        assert!((1..=12).contains(&t.month) && (1..=31).contains(&t.day), "{t:?}");
        assert!(t.hour < 24 && t.minute < 60 && t.second < 60, "{t:?}");
        assert_eq!(i64::from(t.weekday), (days(&t) + 3) % 7 + 1, "{t:?}");
        // No place on earth is further than 14 hours from UTC.
        let local = days(&t) * 86_400 + i64::from(t.hour * 3600 + t.minute * 60 + t.second);
        let utc = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
        let apart = local - i64::try_from(utc).unwrap();
        assert!(apart.abs() <= 14 * 3600 + 5, "{t:?}: {apart} s from UTC");
    }
}
