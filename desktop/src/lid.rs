//! A Mac with its lid closed cuts its own microphone off, and gives only zeros:
//! https://support.apple.com/guide/security/hardware-microphone-disconnect-secbbd20b00b/web.

/// No lid, as in a desktop computer, is an open one.
#[cfg(target_os = "macos")]
pub fn closed() -> bool {
    use objc2_core_foundation::{CFBoolean, CFDictionary, CFRetained, CFString, CFType};
    use std::ffi::{CStr, c_char};
    #[link(name = "IOKit", kind = "framework")]
    unsafe extern "C" {
        fn IOServiceMatching(name: *const c_char) -> *const CFDictionary;
        fn IOServiceGetMatchingService(port: u32, matching: *const CFDictionary) -> u32;
        fn IORegistryEntryCreateCFProperty(entry: u32, key: &CFString, allocator: *const CFType, options: u32) -> *mut CFType;
        fn IOObjectRelease(object: u32) -> i32;
    }
    const POWER: &CStr = c"IOPMrootDomain";
    // SAFETY: `IOServiceGetMatchingService` takes the dictionary for itself, and refuses one that is null. The value
    // comes with a reference of ours, that `from_raw` gives back.
    let value = unsafe {
        let power = IOServiceGetMatchingService(0, IOServiceMatching(POWER.as_ptr()));
        if power == 0 {
            return false;
        }
        let value = IORegistryEntryCreateCFProperty(power, &CFString::from_static_str("AppleClamshellState"), std::ptr::null(), 0);
        IOObjectRelease(power);
        std::ptr::NonNull::new(value).map(|value| CFRetained::from_raw(value))
    };
    value.is_some_and(|value| value.downcast_ref::<CFBoolean>().is_some_and(CFBoolean::as_bool))
}

#[cfg(not(target_os = "macos"))]
pub fn closed() -> bool {
    false
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    #[test]
    fn it_says_what_the_system_says() {
        let told = std::process::Command::new("ioreg").args(["-r", "-k", "AppleClamshellState", "-d", "1"]).output().unwrap();
        assert_eq!(super::closed(), String::from_utf8_lossy(&told.stdout).contains("\"AppleClamshellState\" = Yes"));
        // Asked every second while Clarim listens for names.
        let start = std::time::Instant::now();
        (0..1000).for_each(|_| _ = super::closed());
        assert!(start.elapsed().as_millis() < 1000, "{:?}", start.elapsed());
    }
}
