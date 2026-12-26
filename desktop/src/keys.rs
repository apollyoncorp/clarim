//! The keys that call an agent, besides its number. On many keyboards, Option and a number write a symbol the person
//! needs: "@" in Spain, "[" and "{" in Germany.

pub const USUAL: &str = "Alt";

/// Asked on the main thread, as the system wants.
#[cfg(target_os = "macos")]
pub fn best() -> &'static str {
    let needed = symbols();
    if needed.is_empty() {
        return USUAL;
    }
    clarim_hub::log::write(&format!("Option and a number write {needed} on this keyboard: the keys are Control + Option + number"));
    "Ctrl+Alt"
}

#[cfg(not(target_os = "macos"))]
pub fn best() -> &'static str {
    USUAL
}

/// What Option writes with the numbers from 1 to 9, in the keyboards the person turned on. A "¡" or a "™" is not missed.
#[cfg(target_os = "macos")]
fn symbols() -> String {
    use objc2_core_foundation::{CFArray, CFDictionary, CFRetained, CFString};
    use std::ptr::NonNull;
    #[link(name = "Carbon", kind = "framework")]
    unsafe extern "C" {
        static kTISPropertyInputSourceType: &'static CFString;
        static kTISTypeKeyboardLayout: &'static CFString;
        fn TISCreateInputSourceList(wanted: *const CFDictionary, installed_too: u8) -> *mut CFArray;
    }
    // SAFETY: the list comes with a reference of ours, that `from_raw` gives back.
    let list = unsafe {
        let wanted = CFDictionary::from_slices(&[kTISPropertyInputSourceType], &[kTISTypeKeyboardLayout]);
        let wanted: *const CFDictionary = (&raw const *wanted).cast();
        NonNull::new(TISCreateInputSourceList(wanted, 0)).map(|list| CFRetained::from_raw(list))
    };
    let Some(list) = list else { return String::new() };
    // SAFETY: the index is inside the list.
    let mut all: Vec<char> = (0..list.count()).flat_map(|index| written(unsafe { list.value_at_index(index) })).collect();
    all.sort_unstable();
    all.dedup();
    all.into_iter().filter(char::is_ascii_punctuation).collect()
}

/// What this keyboard writes with Option and each number.
#[cfg(target_os = "macos")]
fn written(source: *const std::ffi::c_void) -> Vec<char> {
    use objc2_core_foundation::{CFData, CFString};
    use std::ffi::c_void;
    #[link(name = "Carbon", kind = "framework")]
    unsafe extern "C" {
        static kTISPropertyUnicodeKeyLayoutData: &'static CFString;
        fn TISGetInputSourceProperty(source: *const c_void, key: &CFString) -> *const CFData;
        fn LMGetKbdType() -> u8;
        fn UCKeyTranslate(
            layout: *const u8,
            key: u16,
            action: u16,
            modifiers: u32,
            keyboard: u32,
            options: u32,
            dead: *mut u32,
            most: usize,
            length: *mut usize,
            text: *mut u16,
        ) -> i32;
    }
    /// From 1 to 9, where they are on every Mac.
    const NUMBERS: [u16; 9] = [0x12, 0x13, 0x14, 0x15, 0x17, 0x16, 0x1A, 0x1C, 0x19];
    const DISPLAY: u16 = 3;
    const OPTION: u32 = 0x0800 >> 8;
    const NO_DEAD_KEYS: u32 = 1;
    if source.is_null() {
        return Vec::new();
    }
    // SAFETY: the data belongs to the keyboard, which the list keeps, and the text has the size that is told.
    unsafe {
        let data = TISGetInputSourceProperty(source, kTISPropertyUnicodeKeyLayoutData);
        let Some(data) = data.as_ref() else { return Vec::new() };
        let one = |key| {
            let (mut dead, mut length, mut text) = (0, 0, [0_u16; 8]);
            let done = UCKeyTranslate(
                data.byte_ptr(),
                key,
                DISPLAY,
                OPTION,
                LMGetKbdType().into(),
                NO_DEAD_KEYS,
                &mut dead,
                text.len(),
                &mut length,
                text.as_mut_ptr(),
            );
            if done == 0 { String::from_utf16_lossy(&text[..length.min(text.len())]) } else { String::new() }
        };
        NUMBERS.into_iter().map(one).collect::<String>().chars().collect()
    }
}
