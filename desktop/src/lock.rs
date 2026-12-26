//! With the computer locked, whoever is near it is not known to be the person: nobody gives orders, and nothing is read
//! aloud. On a Mac the keys go on working on the lock screen. On Windows they do
//! not, but a voice would still be heard.

#[cfg(target_os = "macos")]
pub fn locked() -> bool {
    // No session is one that is not on the screen, as when another user took the computer.
    objc2_core_graphics::CGSessionCopyCurrentDictionary().is_none_or(|session| says_locked(&session))
}

#[cfg(windows)]
pub fn locked() -> bool {
    use windows_sys::Win32::System::RemoteDesktop::*;
    let (mut info, mut size) = (std::ptr::null_mut(), 0);
    // SAFETY: the system fills `info` with one `WTSINFOEXW`, which is read before it is given back.
    unsafe {
        if WTSQuerySessionInformationW(WTS_CURRENT_SERVER_HANDLE, WTS_CURRENT_SESSION, WTSSessionInfoEx, &mut info, &mut size) == 0 {
            return false;
        }
        let known = size as usize >= size_of::<WTSINFOEXW>();
        let session = known.then(|| std::ptr::read_unaligned(info.cast::<WTSINFOEXW>()));
        WTSFreeMemory(info.cast());
        session.is_some_and(|session| session.Level == 1 && session.Data.WTSInfoExLevel1.SessionFlags == WTS_SESSIONSTATE_LOCK as i32)
    }
}

/// Linux has no single way to ask.
#[cfg(not(any(target_os = "macos", windows)))]
pub fn locked() -> bool {
    false
}

#[cfg(target_os = "macos")]
fn says_locked(session: &objc2_core_foundation::CFDictionary) -> bool {
    use objc2_core_foundation::{CFBoolean, CFNumber, CFRetained, CFString, CFType};
    // SAFETY: the system says that the keys are strings.
    let session = unsafe { &*(session as *const _ as *const objc2_core_foundation::CFDictionary<CFString, CFType>) };
    let value: Option<CFRetained<CFType>> = session.get(&CFString::from_static_str("CGSSessionScreenIsLocked"));
    value.is_some_and(|value| {
        value.downcast_ref::<CFBoolean>().map(CFBoolean::as_bool).or_else(|| Some(value.downcast_ref::<CFNumber>()?.as_i64()? != 0)).unwrap_or(false)
    })
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;
    use objc2_core_foundation::{CFBoolean, CFDictionary, CFString};

    #[test]
    fn only_what_the_system_calls_locked_is_locked() {
        for (key, value, expected) in
            [("CGSSessionScreenIsLocked", true, true), ("CGSSessionScreenIsLocked", false, false), ("kCGSSessionOnConsoleKey", true, false)]
        {
            let session = CFDictionary::from_slices(&[&*CFString::from_static_str(key)], &[CFBoolean::new(value)]);
            assert_eq!(says_locked(session.as_opaque()), expected, "{key}");
        }
    }
}
