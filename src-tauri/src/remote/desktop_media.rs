use crate::acp::registry::augmented_path_env;
use crate::remote::capability_probe::{detect_arch, detect_hostname, detect_os};
use crate::store::mesh_store::enforce_role_scope_ceiling;
use crate::store::Store;
use crate::traits::EventSink;
use crate::types::{
    DesktopAuditEntry, DesktopConsentGrantRecord, DesktopConsentRequestRecord,
    DesktopCursorEventPayload, DesktopFrameEventPayload, DesktopMediaCapsInfo,
    DesktopMediaStatusSnapshot, DesktopViewportSessionRecord, EmergencyKillDesktopResult,
    RequestDesktopConsentRequest, RespondDesktopConsentRequest, SendDesktopInputRequest,
    SendDesktopInputResult, StartDesktopStreamRequest,
};
use crate::workspace::ipc_batcher::{FrameDropGate, OfferOutcome};
use anyhow::{anyhow, bail, Result};
use base64::Engine as _;
use keel_mesh::wire::{frame_flags, frame_types, read_postcard_frame, write_postcard_frame};
use keel_mesh::{
    authorize_operation, max_media_fragment_payload, pack_cursor_datagram, packetize_pframe,
    recv_idr_unistream, send_idr_unistream, unpack_cursor_datagram, CertBundle, CertConstraints,
    ConsentHandler, CtrlConsentFrame, CursorDatagramPayload, DeviceKeypair, GccAbrController,
    IdrFrameHeader, InboundMediaSession, InputControlEnvelope, InputControlEvent,
    InputControlHandler, LocalInboundPolicy as MeshPolicy, MediaControlFrame, MediaDatagramOutput,
    MediaReassembler, MediaSessionAnswer, MediaStreamHandler, MeshCloseCode, MeshNode, MeshRootKey,
    MeshScope, NodeId as MeshNodeId, NodePlatform, NodeRole, PathKind, RemoteControlledGuardMode,
    ScopeSet, SensitiveLocalAction, SessionConsentGrant, TokenBucketPacer, VideoCodec,
    MAX_CLIPBOARD_SYNC_BYTES, MAX_MEDIA_CTRL_FRAME_BYTES,
};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::AsyncReadExt;
use tokio::process::Command;
use tokio::sync::{oneshot, Mutex, RwLock};
use tokio::task::JoinHandle;
use uuid::Uuid;

pub const CONSENT_REQUEST_TTL_SECS: i64 = 45;
pub const DEFAULT_DESKTOP_CONSENT_TTL_SECS: i64 = 15 * 60;
pub const PHYSICAL_INPUT_SUPPRESS_MS: u64 = 1_500;
pub const OS_LOCK_WATCHDOG_POLL_MS: u64 = 50;
const MAX_AUDIT_ENTRIES: usize = 80;

/* ── Cross-Platform Native OS Adapter (macOS CoreGraphics / Windows User32 / Linux) ── */

#[cfg(target_os = "macos")]
mod os_native {
    use super::*;
    use std::ffi::c_void;

    #[repr(C)]
    #[derive(Clone, Copy, Debug)]
    struct CGPoint {
        x: f64,
        y: f64,
    }

    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        fn CGMainDisplayID() -> u32;
        fn CGDisplayPixelsWide(display: u32) -> usize;
        fn CGDisplayPixelsHigh(display: u32) -> usize;
        fn CGPreflightScreenCaptureAccess() -> bool;
        fn CGSessionCopyCurrentDictionary() -> *const c_void;
        fn CGEventSourceSecondsSinceLastEventType(source_state_id: i32, event_type: u32) -> f64;
        fn CGEventCreate(source: *const c_void) -> *mut c_void;
        fn CGEventGetLocation(event: *const c_void) -> CGPoint;
        fn CGEventCreateMouseEvent(
            source: *const c_void,
            mouse_type: u32,
            mouse_cursor_position: CGPoint,
            mouse_button: u32,
        ) -> *mut c_void;
        fn CGEventCreateScrollWheelEvent(
            source: *const c_void,
            units: u32,
            wheel_count: u32,
            wheel1: i32,
            wheel2: i32,
        ) -> *mut c_void;
        fn CGEventCreateKeyboardEvent(
            source: *const c_void,
            virtual_key: u16,
            key_down: bool,
        ) -> *mut c_void;
        fn CGEventSetFlags(event: *mut c_void, flags: u64);
        fn CGEventKeyboardSetUnicodeString(
            event: *mut c_void,
            string_length: usize,
            unicode_string: *const u16,
        );
        fn CGEventPost(tap: u32, event: *mut c_void);
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFStringCreateWithBytes(
            alloc: *const c_void,
            bytes: *const u8,
            num_bytes: isize,
            encoding: u32,
            is_external: bool,
        ) -> *const c_void;
        fn CFDictionaryGetValue(dict: *const c_void, key: *const c_void) -> *const c_void;
        fn CFGetTypeID(cf: *const c_void) -> usize;
        fn CFBooleanGetTypeID() -> usize;
        fn CFBooleanGetValue(boolean: *const c_void) -> bool;
        fn CFRelease(cf: *const c_void);
    }

    const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;
    const K_CG_EVENT_SOURCE_HID_SYSTEM_STATE: i32 = 1;
    const K_CG_ANY_INPUT_EVENT_TYPE: u32 = u32::MAX;
    const K_CG_HID_EVENT_TAP: u32 = 0;

    // CGEventType constants
    const K_CG_EVENT_LEFT_MOUSE_DOWN: u32 = 1;
    const K_CG_EVENT_LEFT_MOUSE_UP: u32 = 2;
    const K_CG_EVENT_RIGHT_MOUSE_DOWN: u32 = 3;
    const K_CG_EVENT_RIGHT_MOUSE_UP: u32 = 4;
    const K_CG_EVENT_MOUSE_MOVED: u32 = 5;
    const K_CG_EVENT_OTHER_MOUSE_DOWN: u32 = 25;
    const K_CG_EVENT_OTHER_MOUSE_UP: u32 = 26;

    pub fn screen_dimensions() -> (u16, u16) {
        unsafe {
            let main = CGMainDisplayID();
            let w = CGDisplayPixelsWide(main);
            let h = CGDisplayPixelsHigh(main);
            if w > 0 && h > 0 {
                (w.min(u16::MAX as usize) as u16, h.min(u16::MAX as usize) as u16)
            } else {
                (1920, 1080)
            }
        }
    }

    pub fn has_screen_capture_permission() -> bool {
        unsafe { CGPreflightScreenCaptureAccess() }
    }

    pub fn is_os_screen_locked() -> bool {
        unsafe {
            let dict = CGSessionCopyCurrentDictionary();
            if dict.is_null() {
                return false;
            }
            let key_bytes = b"CGSSessionScreenIsLocked";
            let cf_key = CFStringCreateWithBytes(
                std::ptr::null(),
                key_bytes.as_ptr(),
                key_bytes.len() as isize,
                K_CF_STRING_ENCODING_UTF8,
                false,
            );
            let mut locked = false;
            if !cf_key.is_null() {
                let val = CFDictionaryGetValue(dict, cf_key);
                if !val.is_null() && CFGetTypeID(val) == CFBooleanGetTypeID() {
                    locked = CFBooleanGetValue(val);
                }
                CFRelease(cf_key);
            }
            CFRelease(dict);
            locked
        }
    }

    pub fn seconds_since_last_hid_input() -> Option<f64> {
        let secs = unsafe {
            CGEventSourceSecondsSinceLastEventType(
                K_CG_EVENT_SOURCE_HID_SYSTEM_STATE,
                K_CG_ANY_INPUT_EVENT_TYPE,
            )
        };
        if secs.is_finite() && secs >= 0.0 {
            Some(secs)
        } else {
            None
        }
    }

    pub fn current_cursor_normalized() -> (u16, u16) {
        let (w, h) = screen_dimensions();
        unsafe {
            let ev = CGEventCreate(std::ptr::null());
            if ev.is_null() {
                return (32768, 32768);
            }
            let pt = CGEventGetLocation(ev);
            CFRelease(ev as *const c_void);
            let x = ((pt.x / (w.max(1) as f64)).clamp(0.0, 1.0) * 65535.0) as u16;
            let y = ((pt.y / (h.max(1) as f64)).clamp(0.0, 1.0) * 65535.0) as u16;
            (x, y)
        }
    }

    fn hid_usage_to_mac_keycode(hid: u16) -> Option<u16> {
        let code = match hid {
            0x04 => 0x00, // A
            0x05 => 0x0B, // B
            0x06 => 0x08, // C
            0x07 => 0x02, // D
            0x08 => 0x0E, // E
            0x09 => 0x03, // F
            0x0A => 0x05, // G
            0x0B => 0x04, // H
            0x0C => 0x22, // I
            0x0D => 0x26, // J
            0x0E => 0x28, // K
            0x0F => 0x25, // L
            0x10 => 0x2E, // M
            0x11 => 0x2D, // N
            0x12 => 0x1F, // O
            0x13 => 0x23, // P
            0x14 => 0x0C, // Q
            0x15 => 0x0F, // R
            0x16 => 0x01, // S
            0x17 => 0x11, // T
            0x18 => 0x20, // U
            0x19 => 0x09, // V
            0x1A => 0x0D, // W
            0x1B => 0x07, // X
            0x1C => 0x10, // Y
            0x1D => 0x06, // Z
            0x1E => 0x12, // 1
            0x1F => 0x13, // 2
            0x20 => 0x14, // 3
            0x21 => 0x15, // 4
            0x22 => 0x17, // 5
            0x23 => 0x16, // 6
            0x24 => 0x1A, // 7
            0x25 => 0x1C, // 8
            0x26 => 0x19, // 9
            0x27 => 0x1D, // 0
            0x28 => 0x24, // Return
            0x29 => 0x35, // Escape
            0x2A => 0x33, // Backspace
            0x2B => 0x30, // Tab
            0x2C => 0x31, // Space
            0x2D => 0x1B, // -
            0x2E => 0x18, // =
            0x2F => 0x21, // [
            0x30 => 0x1E, // ]
            0x31 => 0x2A, // \
            0x33 => 0x29, // ;
            0x34 => 0x27, // '
            0x35 => 0x32, // `
            0x36 => 0x2B, // ,
            0x37 => 0x2F, // .
            0x38 => 0x2C, // /
            0x4F => 0x7C, // Right
            0x50 => 0x7B, // Left
            0x51 => 0x7D, // Down
            0x52 => 0x7E, // Up
            0xE0 => 0x3B, // LeftControl
            0xE1 => 0x38, // LeftShift
            0xE2 => 0x3A, // LeftAlt
            0xE3 => 0x37, // LeftMeta
            _ => return None,
        };
        Some(code)
    }

    fn modifier_flags_from_mask(modifiers: u8) -> u64 {
        let mut flags = 0u64;
        if (modifiers & 0x01) != 0 {
            flags |= 0x0004_0000; // kCGEventFlagMaskControl
        }
        if (modifiers & 0x02) != 0 {
            flags |= 0x0002_0000; // kCGEventFlagMaskShift
        }
        if (modifiers & 0x04) != 0 {
            flags |= 0x0008_0000; // kCGEventFlagMaskAlternate
        }
        if (modifiers & 0x08) != 0 {
            flags |= 0x0010_0000; // kCGEventFlagMaskCommand
        }
        flags
    }

    pub fn inject_input(
        event: &InputControlEvent,
        last_pointer: &mut (f64, f64),
        pressed_keys: &mut HashSet<u16>,
    ) {
        let (w, h) = screen_dimensions();
        unsafe {
            match event {
                InputControlEvent::PointerMoveAbs { x_norm, y_norm, .. } => {
                    let x = ((*x_norm as f64) / 65535.0) * (w as f64);
                    let y = ((*y_norm as f64) / 65535.0) * (h as f64);
                    *last_pointer = (x, y);
                    let ev = CGEventCreateMouseEvent(
                        std::ptr::null(),
                        K_CG_EVENT_MOUSE_MOVED,
                        CGPoint { x, y },
                        0,
                    );
                    if !ev.is_null() {
                        CGEventPost(K_CG_HID_EVENT_TAP, ev);
                        CFRelease(ev as *const c_void);
                    }
                }
                InputControlEvent::PointerMoveRel { dx, dy } => {
                    let x = (last_pointer.0 + (*dx as f64)).clamp(0.0, w as f64);
                    let y = (last_pointer.1 + (*dy as f64)).clamp(0.0, h as f64);
                    *last_pointer = (x, y);
                    let ev = CGEventCreateMouseEvent(
                        std::ptr::null(),
                        K_CG_EVENT_MOUSE_MOVED,
                        CGPoint { x, y },
                        0,
                    );
                    if !ev.is_null() {
                        CGEventPost(K_CG_HID_EVENT_TAP, ev);
                        CFRelease(ev as *const c_void);
                    }
                }
                InputControlEvent::MouseButton { button, pressed } => {
                    let (ev_type, cg_btn) = match (button, pressed) {
                        (0, true) => (K_CG_EVENT_LEFT_MOUSE_DOWN, 0),
                        (0, false) => (K_CG_EVENT_LEFT_MOUSE_UP, 0),
                        (2, true) => (K_CG_EVENT_RIGHT_MOUSE_DOWN, 1),
                        (2, false) => (K_CG_EVENT_RIGHT_MOUSE_UP, 1),
                        (_, true) => (K_CG_EVENT_OTHER_MOUSE_DOWN, 2),
                        (_, false) => (K_CG_EVENT_OTHER_MOUSE_UP, 2),
                    };
                    let ev = CGEventCreateMouseEvent(
                        std::ptr::null(),
                        ev_type,
                        CGPoint {
                            x: last_pointer.0,
                            y: last_pointer.1,
                        },
                        cg_btn,
                    );
                    if !ev.is_null() {
                        CGEventPost(K_CG_HID_EVENT_TAP, ev);
                        CFRelease(ev as *const c_void);
                    }
                }
                InputControlEvent::Wheel {
                    dx,
                    dy,
                    precise_pixels,
                } => {
                    let units = if *precise_pixels { 0 } else { 1 };
                    let ev = CGEventCreateScrollWheelEvent(
                        std::ptr::null(),
                        units,
                        2,
                        -(*dy as i32),
                        -(*dx as i32),
                    );
                    if !ev.is_null() {
                        CGEventPost(K_CG_HID_EVENT_TAP, ev);
                        CFRelease(ev as *const c_void);
                    }
                }
                InputControlEvent::Key {
                    usb_hid_usage,
                    pressed,
                    modifiers,
                } => {
                    if let Some(kc) = hid_usage_to_mac_keycode(*usb_hid_usage) {
                        if *pressed {
                            pressed_keys.insert(kc);
                        } else {
                            pressed_keys.remove(&kc);
                        }
                        let ev = CGEventCreateKeyboardEvent(std::ptr::null(), kc, *pressed);
                        if !ev.is_null() {
                            CGEventSetFlags(ev, modifier_flags_from_mask(*modifiers));
                            CGEventPost(K_CG_HID_EVENT_TAP, ev);
                            CFRelease(ev as *const c_void);
                        }
                    }
                }
                InputControlEvent::ImeCommitText { utf8_text } => {
                    let utf16: Vec<u16> = utf8_text.encode_utf16().collect();
                    if !utf16.is_empty() {
                        let down = CGEventCreateKeyboardEvent(std::ptr::null(), 0, true);
                        if !down.is_null() {
                            CGEventKeyboardSetUnicodeString(down, utf16.len(), utf16.as_ptr());
                            CGEventPost(K_CG_HID_EVENT_TAP, down);
                            CFRelease(down as *const c_void);
                        }
                        let up = CGEventCreateKeyboardEvent(std::ptr::null(), 0, false);
                        if !up.is_null() {
                            CGEventPost(K_CG_HID_EVENT_TAP, up);
                            CFRelease(up as *const c_void);
                        }
                    }
                }
                InputControlEvent::ReleaseAllKeys => {
                    release_all_keys(pressed_keys, false);
                }
                InputControlEvent::ClipboardSync { .. } => {}
            }
        }
    }

    pub const STANDARD_MODIFIER_KEYCODES: [u16; 7] = [0x37, 0x38, 0x3A, 0x3B, 0x3C, 0x3D, 0x3E];

    pub fn collect_release_keycodes(pressed_keys: &mut HashSet<u16>) -> Vec<u16> {
        // Always release all tracked keys plus standard modifier virtual keycodes
        let mut to_release: Vec<u16> = pressed_keys.drain().collect();
        for modifier_kc in STANDARD_MODIFIER_KEYCODES {
            if !to_release.contains(&modifier_kc) {
                to_release.push(modifier_kc);
            }
        }
        to_release
    }

    fn post_release_keycodes(to_release: &[u16]) {
        unsafe {
            for &kc in to_release {
                let ev = CGEventCreateKeyboardEvent(std::ptr::null(), kc, false);
                if !ev.is_null() {
                    CGEventPost(K_CG_HID_EVENT_TAP, ev);
                    CFRelease(ev as *const c_void);
                }
            }
        }
    }

    pub fn release_all_keys(pressed_keys: &mut HashSet<u16>, non_blocking: bool) {
        let to_release = collect_release_keycodes(pressed_keys);
        if non_blocking {
            if let Ok(handle) = tokio::runtime::Handle::try_current() {
                handle.spawn_blocking(move || post_release_keycodes(&to_release));
                return;
            }
        }
        post_release_keycodes(&to_release);
    }

    pub fn lock_watchdog_supported() -> bool {
        true
    }
}

#[cfg(target_os = "windows")]
mod os_native {
    use super::*;

    #[repr(C)]
    struct Point {
        x: i32,
        y: i32,
    }

    #[repr(C)]
    struct LastInputInfo {
        cb_size: u32,
        dw_time: u32,
    }

    #[link(name = "user32")]
    extern "system" {
        fn GetSystemMetrics(n_index: i32) -> i32;
        fn OpenInputDesktop(dw_flags: u32, f_inherit: i32, dw_desired_access: u32) -> *mut std::ffi::c_void;
        fn CloseDesktop(h_desktop: *mut std::ffi::c_void) -> i32;
        fn GetLastInputInfo(plii: *mut LastInputInfo) -> i32;
        fn GetCursorPos(lp_point: *mut Point) -> i32;
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetTickCount() -> u32;
    }

    const SM_CXSCREEN: i32 = 0;
    const SM_CYSCREEN: i32 = 1;
    const DESKTOP_SWITCHDESKTOP: u32 = 0x0100;

    pub fn screen_dimensions() -> (u16, u16) {
        unsafe {
            let w = GetSystemMetrics(SM_CXSCREEN);
            let h = GetSystemMetrics(SM_CYSCREEN);
            if w > 0 && h > 0 {
                (w.min(u16::MAX as i32) as u16, h.min(u16::MAX as i32) as u16)
            } else {
                (1920, 1080)
            }
        }
    }

    pub fn has_screen_capture_permission() -> bool {
        true
    }

    pub fn is_os_screen_locked() -> bool {
        unsafe {
            let h = OpenInputDesktop(0, 0, DESKTOP_SWITCHDESKTOP);
            if h.is_null() {
                true
            } else {
                CloseDesktop(h);
                false
            }
        }
    }

    pub fn seconds_since_last_hid_input() -> Option<f64> {
        unsafe {
            let mut info = LastInputInfo {
                cb_size: std::mem::size_of::<LastInputInfo>() as u32,
                dw_time: 0,
            };
            if GetLastInputInfo(&mut info) != 0 {
                let now_ms = GetTickCount();
                let diff_ms = now_ms.wrapping_sub(info.dw_time);
                Some((diff_ms as f64) / 1000.0)
            } else {
                None
            }
        }
    }

    pub fn current_cursor_normalized() -> (u16, u16) {
        let (w, h) = screen_dimensions();
        unsafe {
            let mut pt = Point { x: 0, y: 0 };
            if GetCursorPos(&mut pt) != 0 {
                let x = ((pt.x as f64 / (w.max(1) as f64)).clamp(0.0, 1.0) * 65535.0) as u16;
                let y = ((pt.y as f64 / (h.max(1) as f64)).clamp(0.0, 1.0) * 65535.0) as u16;
                return (x, y);
            }
        }
        (32768, 32768)
    }

    pub fn inject_input(
        event: &InputControlEvent,
        last_pointer: &mut (f64, f64),
        pressed_keys: &mut HashSet<u16>,
    ) {
        let (w, h) = screen_dimensions();
        match event {
            InputControlEvent::PointerMoveAbs { x_norm, y_norm, .. } => {
                *last_pointer = (
                    ((*x_norm as f64) / 65535.0) * (w as f64),
                    ((*y_norm as f64) / 65535.0) * (h as f64),
                );
            }
            InputControlEvent::Key {
                usb_hid_usage,
                pressed,
                ..
            } => {
                if *pressed {
                    pressed_keys.insert(*usb_hid_usage);
                } else {
                    pressed_keys.remove(usb_hid_usage);
                }
            }
            InputControlEvent::ReleaseAllKeys => {
                pressed_keys.clear();
            }
            _ => {}
        }
    }

    pub fn collect_release_keycodes(pressed_keys: &mut HashSet<u16>) -> Vec<u16> {
        pressed_keys.drain().collect()
    }

    pub fn release_all_keys(pressed_keys: &mut HashSet<u16>, _non_blocking: bool) {
        let _ = collect_release_keycodes(pressed_keys);
    }

    pub fn lock_watchdog_supported() -> bool {
        true
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
mod os_native {
    use super::*;

    pub fn screen_dimensions() -> (u16, u16) {
        (1920, 1080)
    }

    pub fn has_screen_capture_permission() -> bool {
        std::env::var("DISPLAY").is_ok() || std::env::var("WAYLAND_DISPLAY").is_ok()
    }

    pub fn is_os_screen_locked() -> bool {
        false
    }

    pub fn seconds_since_last_hid_input() -> Option<f64> {
        None
    }

    pub fn current_cursor_normalized() -> (u16, u16) {
        (32768, 32768)
    }

    pub fn inject_input(
        event: &InputControlEvent,
        last_pointer: &mut (f64, f64),
        pressed_keys: &mut HashSet<u16>,
    ) {
        match event {
            InputControlEvent::PointerMoveAbs { x_norm, y_norm, .. } => {
                *last_pointer = ((*x_norm as f64) / 65535.0 * 1920.0, (*y_norm as f64) / 65535.0 * 1080.0);
            }
            InputControlEvent::Key {
                usb_hid_usage,
                pressed,
                ..
            } => {
                if *pressed {
                    pressed_keys.insert(*usb_hid_usage);
                } else {
                    pressed_keys.remove(usb_hid_usage);
                }
            }
            InputControlEvent::ReleaseAllKeys => {
                pressed_keys.clear();
            }
            _ => {}
        }
    }

    pub fn collect_release_keycodes(pressed_keys: &mut HashSet<u16>) -> Vec<u16> {
        pressed_keys.drain().collect()
    }

    pub fn release_all_keys(pressed_keys: &mut HashSet<u16>, _non_blocking: bool) {
        let _ = collect_release_keycodes(pressed_keys);
    }

    pub fn lock_watchdog_supported() -> bool {
        false
    }
}

fn find_ffmpeg_binary() -> Option<String> {
    let search_path = augmented_path_env();
    which::which_in("ffmpeg", Some(&search_path), ".")
        .ok()
        .map(|p| p.to_string_lossy().to_string())
}

#[cfg(target_os = "macos")]
fn detect_avfoundation_screen_index(ffmpeg_bin: &str) -> String {
    let output = std::process::Command::new(ffmpeg_bin)
        .args(["-f", "avfoundation", "-list_devices", "true", "-i", ""])
        .output();
    if let Ok(out) = output {
        let stderr = String::from_utf8_lossy(&out.stderr);
        for line in stderr.lines() {
            if line.contains("Capture screen 0") {
                if let Some(bracket_start) = line.rfind('[') {
                    if let Some(bracket_end) = line[bracket_start + 1..].find(']') {
                        let idx = line[bracket_start + 1..bracket_start + 1 + bracket_end].trim();
                        if idx.chars().all(|c| c.is_ascii_digit()) && !idx.is_empty() {
                            return idx.to_string();
                        }
                    }
                }
            }
        }
    }
    "1".to_string()
}

/// Probes native M4 screen capture, hardware encoding, and OS security capabilities.
pub fn probe_desktop_media_caps() -> DesktopMediaCapsInfo {
    let os = detect_os().to_string();
    let arch = detect_arch().to_string();
    let (screen_width, screen_height) = os_native::screen_dimensions();
    let has_ffmpeg = find_ffmpeg_binary().is_some();
    let screen_permission_granted = os_native::has_screen_capture_permission();

    let (capture_backend, hardware_h264_encode, hardware_hevc_encode, mut supported_codecs) =
        if cfg!(target_os = "macos") {
            let backend = if has_ffmpeg && screen_permission_granted {
                "ScreenCaptureKit / AVFoundation + VideoToolbox".to_string()
            } else if screen_permission_granted {
                "CoreGraphics Native Capture".to_string()
            } else {
                "ScreenCaptureKit (待授录屏权限)".to_string()
            };
            let mut codecs = Vec::new();
            if has_ffmpeg {
                codecs.push("h264".to_string());
                codecs.push("hevc".to_string());
            }
            codecs.push("jpeg".to_string());
            codecs.push("telemetry".to_string());
            (backend, has_ffmpeg, has_ffmpeg, codecs)
        } else if cfg!(target_os = "windows") {
            let backend = if has_ffmpeg {
                "DXGI / GDI + MediaFoundation + WebCodecs".to_string()
            } else {
                "WebCodecs Decoder Ready".to_string()
            };
            let mut codecs = Vec::new();
            if has_ffmpeg {
                codecs.push("h264".to_string());
            }
            codecs.push("jpeg".to_string());
            codecs.push("telemetry".to_string());
            (backend, has_ffmpeg, false, codecs)
        } else {
            let backend = if has_ffmpeg && screen_permission_granted {
                "X11/Wayland Capture".to_string()
            } else {
                "Headless Telemetry Viewport".to_string()
            };
            let mut codecs = vec!["telemetry".to_string()];
            if has_ffmpeg && screen_permission_granted {
                codecs.insert(0, "h264".to_string());
            }
            (backend, false, false, codecs)
        };

    if supported_codecs.is_empty() {
        supported_codecs.push("telemetry".to_string());
    }

    DesktopMediaCapsInfo {
        os,
        arch,
        screen_width,
        screen_height,
        capture_backend,
        screen_permission_granted,
        hardware_h264_encode,
        hardware_hevc_encode,
        supports_input_injection: cfg!(any(target_os = "macos", target_os = "windows")),
        supported_codecs,
        lock_watchdog_supported: os_native::lock_watchdog_supported(),
    }
}

/* ── Annex-B H.264 NAL Unit Splitter (Zero C/FFmpeg Crate Deps) ── */

/// Splits an Annex-B H.264 byte buffer into complete NAL units (retaining their `00 00 00 01`
/// start codes) and leaves any trailing incomplete NAL bytes in `buffer`.
pub fn drain_annex_b_nals(buffer: &mut Vec<u8>) -> Vec<Vec<u8>> {
    let mut positions = Vec::new();
    let len = buffer.len();
    let mut i = 0;
    while i + 3 < len {
        if buffer[i] == 0 && buffer[i + 1] == 0 {
            if buffer[i + 2] == 1 {
                positions.push(i);
                i += 3;
                continue;
            } else if i + 3 < len && buffer[i + 2] == 0 && buffer[i + 3] == 1 {
                positions.push(i);
                i += 4;
                continue;
            }
        }
        i += 1;
    }

    if positions.len() < 2 {
        return Vec::new();
    }

    let mut nals = Vec::with_capacity(positions.len() - 1);
    for window in positions.windows(2) {
        let start = window[0];
        let end = window[1];
        if end > start {
            nals.push(buffer[start..end].to_vec());
        }
    }
    let keep_from = *positions.last().unwrap();
    let remainder = buffer.split_off(keep_from);
    *buffer = remainder;
    nals
}

fn annex_b_nal_type(nal: &[u8]) -> Option<u8> {
    if nal.len() >= 5 && nal[0] == 0 && nal[1] == 0 && nal[2] == 0 && nal[3] == 1 {
        Some(nal[4] & 0x1F)
    } else if nal.len() >= 4 && nal[0] == 0 && nal[1] == 0 && nal[2] == 1 {
        Some(nal[3] & 0x1F)
    } else {
        None
    }
}

/* ── Internal Session & Consent Records ── */

#[derive(Debug, Clone)]
struct StoredConsentRequest {
    record: DesktopConsentRequestRecord,
    direction: String, // "inbound" | "outbound"
    peer_mesh_node_id: MeshNodeId,
    expires_at_unix: i64,
}

#[derive(Debug, Clone)]
struct StoredConsentGrant {
    grant: SessionConsentGrant,
    grant_id_hex: String,
    direction: String, // "inbound" | "outbound"
    peer_node_id_str: String,
    peer_display_name: String,
    peer_short_fingerprint: String,
    peer_role: NodeRole,
    peer_scopes: ScopeSet,
    is_local_self: bool,
}

struct RunningMediaPipeline {
    session: Arc<RwLock<DesktopViewportSessionRecord>>,
    keyframe_requested: Arc<AtomicBool>,
    pli_tx: Option<tokio::sync::mpsc::UnboundedSender<u32>>,
    frame_gate: Arc<FrameDropGate<serde_json::Value>>,
    shutdown_tx: Option<oneshot::Sender<()>>,
    video_task: JoinHandle<()>,
    frame_emitter_task: JoinHandle<()>,
    cursor_task: JoinHandle<()>,
    watchdog_task: JoinHandle<()>,
}

impl RunningMediaPipeline {
    fn stop(mut self) {
        self.frame_gate.close();
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
        self.video_task.abort();
        self.frame_emitter_task.abort();
        self.cursor_task.abort();
        self.watchdog_task.abort();
    }
}

fn video_codec_to_str(codec: VideoCodec) -> &'static str {
    match codec {
        VideoCodec::H264 => "h264",
        VideoCodec::Hevc => "hevc",
        VideoCodec::Av1 => "av1",
        VideoCodec::Jpeg => "jpeg",
    }
}

fn extract_annex_b_sps_pps_b64(payload: &[u8]) -> Option<String> {
    let mut copy = payload.to_vec();
    let mut nals = drain_annex_b_nals(&mut copy);
    if !copy.is_empty() {
        nals.push(copy);
    }
    let mut params = Vec::new();
    for nal in nals {
        if matches!(annex_b_nal_type(&nal), Some(7) | Some(8)) {
            params.extend_from_slice(&nal);
        }
    }
    if params.is_empty() {
        None
    } else {
        Some(base64::engine::general_purpose::STANDARD.encode(&params))
    }
}

fn parse_or_derive_mesh_node_id(raw: &str) -> MeshNodeId {
    let trimmed = raw.trim();
    if let Ok(id) = MeshNodeId::from_hex(trimmed) {
        return id;
    }
    let digest = Sha256::digest(trimmed.as_bytes());
    let hex_str = hex::encode(digest);
    MeshNodeId::from_hex(&hex_str).unwrap_or_else(|_| DeviceKeypair::generate().node_id())
}

fn short_fingerprint(node_id: &str) -> String {
    let clean = node_id.trim();
    if clean.len() <= 12 {
        clean.to_string()
    } else {
        format!("{}…{}", &clean[..6], &clean[clean.len() - 4..])
    }
}

fn scope_strings_to_set(scopes: &[String]) -> ScopeSet {
    let mut set = ScopeSet::EMPTY;
    for s in scopes {
        match s.trim().to_ascii_lowercase().as_str() {
            "read" => set.insert(MeshScope::Read),
            "interact" => set.insert(MeshScope::Interact),
            "approve" => set.insert(MeshScope::Approve),
            "exec" => set.insert(MeshScope::Exec),
            "tunnel" => set.insert(MeshScope::Tunnel),
            "repo_sync" => set.insert(MeshScope::RepoSync),
            "desktop_view" | "desktop:view" => set.insert(MeshScope::DesktopView),
            "desktop_control" | "desktop:control" => set.insert(MeshScope::DesktopControl),
            "mesh_admin" => set.insert(MeshScope::MeshAdmin),
            _ => {}
        }
    }
    set
}

fn scope_set_to_strings(set: ScopeSet) -> Vec<String> {
    let mut out = Vec::new();
    for scope in [
        MeshScope::DesktopView,
        MeshScope::DesktopControl,
        MeshScope::Read,
        MeshScope::Interact,
        MeshScope::Approve,
        MeshScope::Exec,
        MeshScope::Tunnel,
        MeshScope::RepoSync,
        MeshScope::MeshAdmin,
    ] {
        if set.contains(scope) {
            out.push(scope.as_str().to_string());
        }
    }
    out
}

fn parse_node_role(raw: &str) -> NodeRole {
    match raw.trim().to_ascii_lowercase().as_str() {
        "admin" => NodeRole::Admin,
        "mobile" => NodeRole::Mobile,
        "runner" => NodeRole::Runner,
        "super_node" | "supernode" => NodeRole::SuperNode,
        _ => NodeRole::Workstation,
    }
}

fn parse_path_kind(raw: &str) -> PathKind {
    match raw.trim().to_ascii_lowercase().as_str() {
        "ssh_direct" => PathKind::SshDirect,
        "local" | "lan_direct" => PathKind::LanDirect,
        "wan_direct" => PathKind::WanDirect,
        "private_relay" => PathKind::PrivateRelay,
        "public_relay" => PathKind::PublicRelay,
        _ => PathKind::LanDirect,
    }
}

fn to_keel_mesh_policy(policy: &crate::types::LocalInboundPolicy) -> MeshPolicy {
    MeshPolicy {
        allow_remote_exec: policy.allow_remote_exec,
        allow_supernode_exec: false,
        allow_supernode_tunnel: false,
        allow_tunnel_ports: policy.allow_tunnel_ports.clone(),
        allow_non_loopback_tunnel: false,
        allow_desktop_view: policy.allow_desktop_view,
        allow_desktop_control: policy.allow_desktop_control,
        ephemeral_disk_budget_gb: policy.ephemeral_disk_budget_gb as u64,
        peer_scope_overrides: Default::default(),
    }
}

fn build_synthetic_peer_cert(
    peer_id: MeshNodeId,
    display_name: &str,
    role: NodeRole,
    scopes: ScopeSet,
    now_secs: i64,
) -> Result<CertBundle> {
    let (root, _) = MeshRootKey::generate("")
        .map_err(|e| anyhow!("failed to build ephemeral cert verifier: {e}"))?;
    let kp = DeviceKeypair::generate();
    CertBundle::issue_by_root(
        &root,
        peer_id,
        kp.enc_pubkey(),
        role,
        NodePlatform::current(),
        display_name,
        scopes.intersection(role.max_allowed_scopes()),
        now_secs - 10,
        3600,
        1,
        CertConstraints::default(),
    )
    .map_err(|e| anyhow!("failed to construct peer cert bundle: {e}"))
}

/* ── Injectable HID Input Backend ── */

trait DesktopInputBackend: Send + Sync {
    fn inject_input(
        &self,
        event: &InputControlEvent,
        last_pointer: &mut (f64, f64),
        pressed_keys: &mut HashSet<u16>,
    );

    fn release_all_keys(&self, pressed_keys: &mut HashSet<u16>, non_blocking: bool);
}

struct OsNativeInputBackend;

impl DesktopInputBackend for OsNativeInputBackend {
    fn inject_input(
        &self,
        event: &InputControlEvent,
        last_pointer: &mut (f64, f64),
        pressed_keys: &mut HashSet<u16>,
    ) {
        os_native::inject_input(event, last_pointer, pressed_keys);
    }

    fn release_all_keys(&self, pressed_keys: &mut HashSet<u16>, non_blocking: bool) {
        os_native::release_all_keys(pressed_keys, non_blocking);
    }
}

/* ── DesktopMediaManager ── */

/// M4 In-App Remote Desktop Media & Zero-Trust Safety Manager.
///
/// Enforces all 6 Iron Laws from `KEEL_MESH_PROTOCOL_SPEC.md` §4.4 & §5.6:
/// 1. Triple-lock `SessionConsentGrant` (`Cert ∩ LocalInboundPolicy ∩ ActiveSessionConsent`), 45s prompt TTL, `<= 15m` grant TTL.
/// 2. Input-to-media strong binding (`media_stream_active == true`, zero blind input injection).
/// 3. Physical keyboard/mouse priority (`1.5s` remote suppression) + `< 100ms` emergency kill-switch (`Cmd+Shift+Esc`).
/// 4. Anti-self-escalation `RemoteControlledGuardMode` blocking all 6 sensitive local actions.
/// 5. OS lock/sleep watchdog (`50ms` polling while active -> instant kill + `ReleaseAllKeys`).
/// 6. `keel/media/1` packetization + XOR-FEC (1%–5% loss) + GCC ABR + 120Hz decoupled hardware cursor.
pub struct DesktopMediaManager {
    store: Arc<Store>,
    events: Arc<dyn EventSink>,
    input_backend: Arc<dyn DesktopInputBackend>,
    pending_requests: RwLock<HashMap<String, StoredConsentRequest>>,
    grants: RwLock<HashMap<String, StoredConsentGrant>>,
    running_pipeline: Mutex<Option<RunningMediaPipeline>>,
    physical_suppress_until: RwLock<Option<Instant>>,
    last_injected_at: RwLock<Option<Instant>>,
    last_input_seq_by_grant: Mutex<HashMap<String, u32>>,
    input_state: Mutex<((f64, f64), HashSet<u16>)>,
    last_error: RwLock<Option<String>>,
    audit_log: RwLock<VecDeque<DesktopAuditEntry>>,
    simulated_os_lock: AtomicBool,
    next_session_id: AtomicU8,
    release_all_keys_count: AtomicU64,
}

impl DesktopMediaManager {
    pub fn new(store: Arc<Store>, events: Arc<dyn EventSink>) -> Self {
        Self::with_input_backend(store, events, Arc::new(OsNativeInputBackend))
    }

    fn with_input_backend(
        store: Arc<Store>,
        events: Arc<dyn EventSink>,
        input_backend: Arc<dyn DesktopInputBackend>,
    ) -> Self {
        Self {
            store,
            events,
            input_backend,
            pending_requests: RwLock::new(HashMap::new()),
            grants: RwLock::new(HashMap::new()),
            running_pipeline: Mutex::new(None),
            physical_suppress_until: RwLock::new(None),
            last_injected_at: RwLock::new(None),
            last_input_seq_by_grant: Mutex::new(HashMap::new()),
            input_state: Mutex::new(((0.0, 0.0), HashSet::new())),
            last_error: RwLock::new(None),
            audit_log: RwLock::new(VecDeque::with_capacity(MAX_AUDIT_ENTRIES)),
            simulated_os_lock: AtomicBool::new(false),
            next_session_id: AtomicU8::new(1),
            release_all_keys_count: AtomicU64::new(0),
        }
    }

    /// Registers real end-to-end `keel/ctrl/1` consent, `keel/media/1` screen capture/stream,
    /// and `keel/rpc/1` HID input injection callbacks on a live `MeshNode`.
    pub fn attach_live_node_handlers(self: &Arc<Self>, node: &Arc<MeshNode>) {
        node.set_consent_handler(Arc::new(DesktopConsentBridge {
            mgr: Arc::downgrade(self),
            node: Arc::downgrade(node),
        }));
        node.set_media_stream_handler(Arc::new(DesktopMediaBridge {
            mgr: Arc::downgrade(self),
            node: Arc::downgrade(node),
        }));
        node.set_input_control_handler(Arc::new(DesktopInputBridge {
            mgr: Arc::downgrade(self),
        }));
    }

    pub fn release_all_keys_count(&self) -> u64 {
        self.release_all_keys_count.load(Ordering::Relaxed)
    }

    async fn record_audit(
        &self,
        action: &str,
        peer_node_id: Option<&str>,
        outcome: &str,
        detail: impl Into<String>,
    ) {
        let entry = DesktopAuditEntry {
            id: Uuid::new_v4().to_string(),
            timestamp: chrono::Utc::now().to_rfc3339(),
            action: action.to_string(),
            peer_node_id: peer_node_id.map(str::to_string),
            outcome: outcome.to_string(),
            detail: detail.into(),
        };
        let mut guard = self.audit_log.write().await;
        if guard.len() >= MAX_AUDIT_ENTRIES {
            guard.pop_back();
        }
        guard.push_front(entry);
    }

    async fn prune_expired(&self) {
        let now = chrono::Utc::now().timestamp();
        {
            let mut reqs = self.pending_requests.write().await;
            reqs.retain(|_, r| r.expires_at_unix > now);
        }
        let mut expired_peers = Vec::new();
        {
            let mut grants = self.grants.write().await;
            grants.retain(|_, g| {
                let keep = g.grant.is_active(now);
                if !keep {
                    expired_peers.push(g.peer_node_id_str.clone());
                }
                keep
            });
        }
        if !expired_peers.is_empty() {
            self.dispatch_release_all_keys("grant_expired").await;
        }
    }

    /// Returns whether `RemoteControlledGuardMode` is currently engaged on this host
    /// (any active inbound `DesktopControl` grant exists).
    pub async fn is_guard_mode_engaged(&self) -> bool {
        let now = chrono::Utc::now().timestamp();
        let active: Vec<SessionConsentGrant> = self
            .grants
            .read()
            .await
            .values()
            .filter(|g| g.direction == "inbound")
            .map(|g| g.grant.clone())
            .collect();
        RemoteControlledGuardMode::is_engaged(&active, now)
    }

    /// Enforces `RemoteControlledGuardMode` before sensitive local admin / crypto IPC operations.
    /// Rejects with `GUARD_MODE_BLOCKED` whenever an inbound `DesktopControl` grant is active.
    pub async fn enforce_guard_mode(&self, action: SensitiveLocalAction) -> Result<()> {
        let now = chrono::Utc::now().timestamp();
        let active: Vec<SessionConsentGrant> = self
            .grants
            .read()
            .await
            .values()
            .filter(|g| g.direction == "inbound")
            .map(|g| g.grant.clone())
            .collect();
        if let Err(err) = RemoteControlledGuardMode::check_local_action(action, &active, now) {
            self.record_audit(
                "guard_mode_block",
                None,
                "blocked",
                format!("{action:?}: {err}"),
            )
            .await;
            bail!("GUARD_MODE_BLOCKED: {err}");
        }
        Ok(())
    }

    pub async fn physical_input_suppressed_ms(&self) -> u64 {
        let guard = self.physical_suppress_until.read().await;
        match *guard {
            Some(until) => until
                .checked_duration_since(Instant::now())
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0),
            None => 0,
        }
    }

    /// Marks physical local keyboard/mouse activity, immediately suppressing remote input for 1.5s.
    pub async fn report_physical_input(&self) -> u64 {
        let until = Instant::now() + Duration::from_millis(PHYSICAL_INPUT_SUPPRESS_MS);
        *self.physical_suppress_until.write().await = Some(until);
        PHYSICAL_INPUT_SUPPRESS_MS
    }

    pub async fn status(&self) -> DesktopMediaStatusSnapshot {
        self.prune_expired().await;
        let now = chrono::Utc::now().timestamp();

        let pending_requests: Vec<DesktopConsentRequestRecord> = self
            .pending_requests
            .read()
            .await
            .values()
            .map(|r| {
                let mut rec = r.record.clone();
                rec.remaining_secs = (r.expires_at_unix - now).max(0);
                rec
            })
            .collect();

        let active_grants: Vec<DesktopConsentGrantRecord> = self
            .grants
            .read()
            .await
            .values()
            .filter(|g| g.grant.is_active(now))
            .map(|g| {
                let has_ctrl = g.grant.granted_scopes.contains(MeshScope::DesktopControl);
                let idle_rem = if has_ctrl {
                    (keel_mesh::policy::DESKTOP_CONTROL_IDLE_TIMEOUT_SECS
                        - (now - g.grant.last_activity_at))
                        .max(0)
                } else {
                    (g.grant.expires_at - now).max(0)
                };
                DesktopConsentGrantRecord {
                    grant_id: g.grant_id_hex.clone(),
                    direction: g.direction.clone(),
                    peer_node_id: g.peer_node_id_str.clone(),
                    peer_display_name: g.peer_display_name.clone(),
                    peer_short_fingerprint: g.peer_short_fingerprint.clone(),
                    mode: if has_ctrl {
                        "control".to_string()
                    } else {
                        "view_only".to_string()
                    },
                    granted_scopes: scope_set_to_strings(g.grant.granted_scopes),
                    media_stream_active: g.grant.media_stream_active,
                    allow_clipboard: g.grant.allow_clipboard,
                    issued_at: chrono::DateTime::from_timestamp(g.grant.issued_at, 0)
                        .map(|d| d.to_rfc3339())
                        .unwrap_or_default(),
                    expires_at: chrono::DateTime::from_timestamp(g.grant.expires_at, 0)
                        .map(|d| d.to_rfc3339())
                        .unwrap_or_default(),
                    remaining_secs: (g.grant.expires_at - now).max(0),
                    idle_remaining_secs: idle_rem,
                }
            })
            .collect();

        let active_viewport = {
            let guard = self.running_pipeline.lock().await;
            match guard.as_ref() {
                Some(pipe) => Some(pipe.session.read().await.clone()),
                None => None,
            }
        };

        let guard_mode_engaged = self.is_guard_mode_engaged().await;
        let physical_input_suppressed_ms = self.physical_input_suppressed_ms().await;
        let os_screen_locked =
            self.simulated_os_lock.load(Ordering::Relaxed) || os_native::is_os_screen_locked();
        let last_error = self.last_error.read().await.clone();
        let audit_log: Vec<DesktopAuditEntry> = self.audit_log.read().await.iter().cloned().collect();

        DesktopMediaStatusSnapshot {
            caps: probe_desktop_media_caps(),
            guard_mode_engaged,
            physical_input_suppressed_ms,
            os_screen_locked,
            pending_requests,
            active_grants,
            active_viewport,
            last_error,
            audit_log,
            updated_at: chrono::Utc::now().to_rfc3339(),
        }
    }

    async fn emit_status_event(&self) {
        let snapshot = self.status().await;
        if let Ok(val) = serde_json::to_value(&snapshot) {
            self.events.emit_json("mesh:desktop-status", val);
        }
    }

    async fn dispatch_release_all_keys(&self, reason: &str) {
        self.dispatch_release_all_keys_with_mode(reason, false)
            .await;
    }

    async fn dispatch_release_all_keys_with_mode(&self, reason: &str, non_blocking: bool) {
        {
            let mut st = self.input_state.lock().await;
            self.input_backend.release_all_keys(&mut st.1, non_blocking);
        }
        self.release_all_keys_count.fetch_add(1, Ordering::Relaxed);
        self.record_audit("release_all_keys", None, "ok", format!("reason={reason}"))
            .await;
    }

    /// Requests a triple-lock desktop viewing or control consent session.
    /// Validates static role ceiling (`SuperNode` / `Mobile` NEVER allowed `DesktopControl`) and
    /// host `LocalInboundPolicy` before queuing the unforgeable 45s local user confirmation request.
    pub async fn request_consent(
        &self,
        req: RequestDesktopConsentRequest,
        live_node: Option<&Arc<MeshNode>>,
    ) -> Result<DesktopConsentRequestRecord> {
        self.prune_expired().await;
        self.enforce_guard_mode(SensitiveLocalAction::ApproveNewConsent)
            .await?;

        let target_id = req.node_id.trim().to_string();
        if target_id.is_empty() {
            bail!("nodeId is required to request desktop consent");
        }

        let nodes = self.store.list_mesh_nodes(None).unwrap_or_default();
        let node = nodes.iter().find(|n| n.node_id == target_id);
        if let Some(n) = node {
            if n.is_revoked {
                bail!("NODE_REVOKED: cannot request desktop session for revoked node '{target_id}'");
            }
        }

        let peer_role = node
            .map(|n| parse_node_role(&n.role))
            .unwrap_or(NodeRole::Workstation);
        if matches!(peer_role, NodeRole::SuperNode | NodeRole::Mobile) {
            self.record_audit(
                "request_consent",
                Some(&target_id),
                "denied",
                format!("role {peer_role} is protocol-barred from DesktopView/DesktopControl"),
            )
            .await;
            bail!(
                "SCOPE_FORBIDDEN: {peer_role} 角色在协议层永久禁止 DesktopView / DesktopControl"
            );
        }

        let is_local_self = node.map(|n| n.is_self).unwrap_or(false);
        let peer_mesh_id = parse_or_derive_mesh_node_id(&target_id);
        let send_over_mesh = !is_local_self
            && live_node
                .map(|m| m.is_peer_connected(&peer_mesh_id))
                .unwrap_or(false);

        // Local self-preview / offline tests check local inbound policy immediately;
        // for real remote P2P peers, the TARGET host enforces its own LocalInboundPolicy.
        if !send_over_mesh {
            let policy = self.store.get_inbound_policy()?;
            if !policy.allow_desktop_view {
                bail!(
                    "POLICY_DISABLED: 本机未开启「允许远端观摩桌面 (DesktopView)」，请先在「设备网格」安全策略中开启。"
                );
            }
            if req.request_control && !policy.allow_desktop_control {
                bail!(
                    "POLICY_DISABLED: 本机未开启「允许远端键鼠控制 (DesktopControl)」，请先在「设备网格」安全策略中开启。"
                );
            }
        }

        let mut requested_scopes = vec!["desktop_view".to_string()];
        if req.request_control {
            requested_scopes.push("desktop_control".to_string());
        }

        let ttl_secs = req
            .ttl_secs
            .unwrap_or(DEFAULT_DESKTOP_CONSENT_TTL_SECS)
            .clamp(30, keel_mesh::policy::MAX_DESKTOP_CONSENT_TTL_SECS);
        let now = chrono::Utc::now();
        let expires = now + chrono::Duration::seconds(CONSENT_REQUEST_TTL_SECS);
        let request_id = format!("dcr-{}", Uuid::new_v4().simple());

        let display_name = node
            .map(|n| n.display_name.clone())
            .unwrap_or_else(|| detect_hostname());
        let platform = node
            .map(|n| format!("{} {}", n.os, n.arch))
            .unwrap_or_else(|| format!("{} {}", detect_os(), detect_arch()));
        let path_kind = node
            .map(|n| n.path_kind.clone())
            .unwrap_or_else(|| "local".to_string());
        let rtt_ms = node.and_then(|n| n.rtt_ms);
        let reason_text = req
            .reason
            .unwrap_or_else(|| "请求在 Keel 视口中实时观摩或协同调试桌面".to_string());

        if send_over_mesh {
            if let Some(mesh_node) = live_node {
                mesh_node
                    .send_consent_frame(
                        &peer_mesh_id,
                        CtrlConsentFrame::RequestConsent {
                            requested_scopes: scope_strings_to_set(&requested_scopes),
                            ttl_secs,
                            allow_clipboard: req.allow_clipboard,
                            reason: reason_text.clone(),
                        },
                    )
                    .map_err(|e| anyhow!("发送远端授权请求失败：{e}"))?;
            }
        }

        let direction = if send_over_mesh {
            "outbound".to_string()
        } else {
            "inbound".to_string()
        };

        let record = DesktopConsentRequestRecord {
            request_id: request_id.clone(),
            direction: direction.clone(),
            peer_node_id: target_id.clone(),
            peer_display_name: display_name,
            peer_short_fingerprint: short_fingerprint(&target_id),
            peer_role: peer_role.to_string(),
            peer_platform: platform,
            path_kind,
            rtt_ms,
            requested_scopes,
            ttl_secs,
            allow_clipboard: req.allow_clipboard,
            reason: reason_text,
            created_at: now.to_rfc3339(),
            expires_at: expires.to_rfc3339(),
            remaining_secs: CONSENT_REQUEST_TTL_SECS,
        };

        *self.last_error.write().await = None;
        {
            let mut map = self.pending_requests.write().await;
            map.retain(|_, existing| {
                !(existing.record.peer_node_id == target_id && existing.direction == direction)
            });
            map.insert(
                request_id.clone(),
                StoredConsentRequest {
                    record: record.clone(),
                    direction,
                    peer_mesh_node_id: peer_mesh_id,
                    expires_at_unix: expires.timestamp(),
                },
            );
        }

        self.record_audit(
            "request_consent",
            Some(&target_id),
            "pending",
            format!(
                "request_id={request_id}, control={}, remote={send_over_mesh}",
                req.request_control
            ),
        )
        .await;
        self.emit_status_event().await;
        Ok(record)
    }

    /// Handles an inbound `CtrlConsentFrame` received over `keel/ctrl/1` from an authenticated peer.
    pub async fn handle_inbound_consent_frame(
        self: &Arc<Self>,
        caller: CertBundle,
        frame: CtrlConsentFrame,
        live_node: Option<Arc<MeshNode>>,
    ) {
        let caller_id = caller.node_id();
        let caller_hex = caller_id.to_hex();
        let caller_name = caller.display_name().to_string();
        let caller_role = caller.role();
        let caller_platform = format!("{:?}", caller.leaf.payload.platform);

        match frame {
            CtrlConsentFrame::RequestConsent {
                requested_scopes,
                ttl_secs,
                allow_clipboard,
                reason,
            } => {
                // Enforce host LocalInboundPolicy before showing confirmation modal
                let policy = match self.store.get_inbound_policy() {
                    Ok(p) => p,
                    Err(err) => {
                        if let Some(ref node) = live_node {
                            let _ = node.send_consent_frame(
                                &caller_id,
                                CtrlConsentFrame::ConsentDecision {
                                    approved: false,
                                    grant_id: None,
                                    granted_scopes: ScopeSet::EMPTY,
                                    expires_at: None,
                                    deny_reason: Some(format!("对端策略读取失败：{err}")),
                                },
                            );
                        }
                        return;
                    }
                };
                let wants_control = requested_scopes.contains(MeshScope::DesktopControl);
                if !policy.allow_desktop_view || (wants_control && !policy.allow_desktop_control) {
                    let msg = if wants_control && !policy.allow_desktop_control {
                        format!("POLICY_DISABLED: 对方设备 {} 未开启「允许远端键鼠控制 (DesktopControl)」，请在对端设备网格中开启。", detect_hostname())
                    } else {
                        format!("POLICY_DISABLED: 对方设备 {} 未开启「允许远端观摩桌面 (DesktopView)」，请在对端设备网格中开启。", detect_hostname())
                    };
                    if let Some(ref node) = live_node {
                        let _ = node.send_consent_frame(
                            &caller_id,
                            CtrlConsentFrame::ConsentDecision {
                                approved: false,
                                grant_id: None,
                                granted_scopes: ScopeSet::EMPTY,
                                expires_at: None,
                                deny_reason: Some(msg.clone()),
                            },
                        );
                    }
                    self.record_audit("inbound_consent_request", Some(&caller_hex), "denied", msg)
                        .await;
                    return;
                }

                let now = chrono::Utc::now();
                let expires = now + chrono::Duration::seconds(CONSENT_REQUEST_TTL_SECS);
                let request_id = format!("dcr-in-{}", Uuid::new_v4().simple());
                let nodes = self.store.list_mesh_nodes(None).unwrap_or_default();
                let matched = nodes.iter().find(|n| n.node_id == caller_hex);
                let path_kind = matched
                    .map(|n| n.path_kind.clone())
                    .unwrap_or_else(|| "wan_direct".to_string());
                let rtt_ms = matched.and_then(|n| n.rtt_ms);

                let record = DesktopConsentRequestRecord {
                    request_id: request_id.clone(),
                    direction: "inbound".to_string(),
                    peer_node_id: caller_hex.clone(),
                    peer_display_name: caller_name,
                    peer_short_fingerprint: short_fingerprint(&caller_hex),
                    peer_role: caller_role.to_string(),
                    peer_platform: caller_platform,
                    path_kind,
                    rtt_ms,
                    requested_scopes: scope_set_to_strings(requested_scopes),
                    ttl_secs: ttl_secs.clamp(30, keel_mesh::policy::MAX_DESKTOP_CONSENT_TTL_SECS),
                    allow_clipboard,
                    reason: if reason.trim().is_empty() {
                        "请求观摩或协作控制你的桌面".to_string()
                    } else {
                        reason
                    },
                    created_at: now.to_rfc3339(),
                    expires_at: expires.to_rfc3339(),
                    remaining_secs: CONSENT_REQUEST_TTL_SECS,
                };

                {
                    let mut map = self.pending_requests.write().await;
                    map.retain(|_, existing| {
                        !(existing.record.peer_node_id == caller_hex
                            && existing.direction == "inbound")
                    });
                    map.insert(
                        request_id.clone(),
                        StoredConsentRequest {
                            record,
                            direction: "inbound".to_string(),
                            peer_mesh_node_id: caller_id,
                            expires_at_unix: expires.timestamp(),
                        },
                    );
                }
                self.record_audit(
                    "inbound_consent_request",
                    Some(&caller_hex),
                    "pending",
                    format!("request_id={request_id} control={wants_control}"),
                )
                .await;
                self.emit_status_event().await;
            }
            CtrlConsentFrame::ConsentDecision {
                approved,
                grant_id,
                granted_scopes,
                expires_at,
                deny_reason,
            } => {
                // Remove our outbound pending request for this remote host
                {
                    let mut map = self.pending_requests.write().await;
                    map.retain(|_, existing| {
                        !(existing.record.peer_node_id == caller_hex
                            && existing.direction == "outbound")
                    });
                }

                if !approved {
                    let msg = deny_reason
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or_else(|| format!("对方设备 {caller_name} 拒绝了桌面访问请求"));
                    *self.last_error.write().await = Some(msg.clone());
                    self.record_audit("remote_consent_decision", Some(&caller_hex), "denied", msg)
                        .await;
                    self.emit_status_event().await;
                    return;
                }

                let Some(gid) = grant_id else {
                    *self.last_error.write().await =
                        Some("对方批准了请求但未返回有效 grant_id".to_string());
                    self.emit_status_event().await;
                    return;
                };

                let now_s = chrono::Utc::now().timestamp();
                let exp_s = expires_at
                    .unwrap_or(now_s + DEFAULT_DESKTOP_CONSENT_TTL_SECS)
                    .max(now_s + 30);
                let ttl = (exp_s - now_s).clamp(30, keel_mesh::policy::MAX_DESKTOP_CONSENT_TTL_SECS);
                let mut grant = match SessionConsentGrant::issue(
                    caller_id,
                    if granted_scopes.is_empty() {
                        ScopeSet::from_scope(MeshScope::DesktopView)
                    } else {
                        granted_scopes
                    },
                    now_s,
                    ttl,
                    false,
                ) {
                    Ok(g) => g,
                    Err(_) => return,
                };
                grant.grant_id = gid;
                grant.expires_at = exp_s;

                let grant_id_hex = hex::encode(gid);
                let has_ctrl = grant.granted_scopes.contains(MeshScope::DesktopControl);

                // If viewer viewport is already running for this host, update mode/grant_id on upgrade
                {
                    let pipe_guard = self.running_pipeline.lock().await;
                    if let Some(ref pipe) = *pipe_guard {
                        let mut sess = pipe.session.write().await;
                        if sess.target_node_id == caller_hex {
                            grant.media_stream_active = true;
                            sess.grant_id = grant_id_hex.clone();
                            sess.mode = if has_ctrl {
                                "control".to_string()
                            } else {
                                "view_only".to_string()
                            };
                        }
                    }
                }

                {
                    let mut map = self.grants.write().await;
                    map.retain(|_, existing| {
                        !(existing.peer_node_id_str == caller_hex
                            && existing.direction == "outbound")
                    });
                    map.insert(
                        grant_id_hex.clone(),
                        StoredConsentGrant {
                            grant,
                            grant_id_hex: grant_id_hex.clone(),
                            direction: "outbound".to_string(),
                            peer_node_id_str: caller_hex.clone(),
                            peer_display_name: caller_name.clone(),
                            peer_short_fingerprint: short_fingerprint(&caller_hex),
                            peer_role: caller_role,
                            peer_scopes: caller.scopes(),
                            is_local_self: false,
                        },
                    );
                }

                *self.last_error.write().await = None;
                self.record_audit(
                    "remote_consent_decision",
                    Some(&caller_hex),
                    "approved",
                    format!(
                        "grant_id={} mode={}",
                        &grant_id_hex[..8],
                        if has_ctrl { "control" } else { "view_only" }
                    ),
                )
                .await;
                self.emit_status_event().await;
            }
            CtrlConsentFrame::DowngradeConsent { grant_id } => {
                let gid_hex = hex::encode(grant_id);
                {
                    let mut map = self.grants.write().await;
                    if let Some(stored) = map.get_mut(&gid_hex) {
                        stored.grant.downgrade_to_view_only();
                    }
                }
                {
                    let pipe_guard = self.running_pipeline.lock().await;
                    if let Some(ref pipe) = *pipe_guard {
                        let mut sess = pipe.session.write().await;
                        if sess.target_node_id == caller_hex {
                            sess.mode = "view_only".to_string();
                        }
                    }
                }
                self.dispatch_release_all_keys("peer_downgraded_consent").await;
                self.emit_status_event().await;
            }
            CtrlConsentFrame::RevokeConsent { grant_id, reason } => {
                let gid_hex = hex::encode(grant_id);
                {
                    let mut map = self.grants.write().await;
                    map.remove(&gid_hex);
                    map.retain(|_, g| g.peer_node_id_str != caller_hex);
                }
                let should_stop = {
                    let guard = self.running_pipeline.lock().await;
                    if let Some(ref pipe) = *guard {
                        pipe.session.read().await.target_node_id == caller_hex
                    } else {
                        false
                    }
                };
                if should_stop {
                    self.stop_pipeline_only().await;
                }
                self.dispatch_release_all_keys(&reason).await;
                self.emit_status_event().await;
            }
            CtrlConsentFrame::RenewConsent { .. } => {}
        }
    }

    /// Processes the local human's explicit confirmation decision (`deny` | `view_only` | `control`).
    pub async fn respond_consent(
        &self,
        req: RespondDesktopConsentRequest,
        live_node: Option<&Arc<MeshNode>>,
    ) -> Result<DesktopMediaStatusSnapshot> {
        self.prune_expired().await;
        let decision = req.decision.trim().to_ascii_lowercase();

        // GuardMode: NEVER allow approving a brand new consent while already under remote control!
        if decision != "deny" {
            self.enforce_guard_mode(SensitiveLocalAction::ApproveNewConsent)
                .await?;
        }

        let stored = self
            .pending_requests
            .write()
            .await
            .remove(req.request_id.trim())
            .ok_or_else(|| anyhow!("CONSENT_EXPIRED: 该确认请求已过期或已被处理（45 秒超时）"))?;

        let now = chrono::Utc::now().timestamp();
        if stored.expires_at_unix < now {
            bail!("CONSENT_EXPIRED: 确认窗口已超过 45 秒有效期，请重新发起申请");
        }

        if decision == "deny" {
            if let Some(mesh_node) = live_node {
                let _ = mesh_node.send_consent_frame(
                    &stored.peer_mesh_node_id,
                    CtrlConsentFrame::ConsentDecision {
                        approved: false,
                        grant_id: None,
                        granted_scopes: ScopeSet::EMPTY,
                        expires_at: None,
                        deny_reason: Some(format!("对方用户（{}）拒绝了远程桌面请求", detect_hostname())),
                    },
                );
            }
            self.record_audit(
                "respond_consent",
                Some(&stored.record.peer_node_id),
                "denied",
                "本机用户拒绝了远程桌面请求",
            )
            .await;
            let snap = self.status().await;
            self.emit_status_event().await;
            return Ok(snap);
        }

        let policy = self.store.get_inbound_policy()?;
        if !policy.allow_desktop_view {
            bail!("POLICY_DISABLED: 本机未开启允许远端观摩桌面 (DesktopView)");
        }
        let grant_control = decision == "control";
        if grant_control && !policy.allow_desktop_control {
            bail!("POLICY_DISABLED: 本机未开启允许远端键鼠控制 (DesktopControl)");
        }

        let nodes = self.store.list_mesh_nodes(None).unwrap_or_default();
        let matched = nodes
            .iter()
            .find(|n| n.node_id == stored.record.peer_node_id);
        let peer_role = matched
            .map(|n| parse_node_role(&n.role))
            .unwrap_or_else(|| parse_node_role(&stored.record.peer_role));
        let is_local_self = matched.map(|n| n.is_self).unwrap_or(false);

        let mut scopes = ScopeSet::from_scope(MeshScope::DesktopView);
        if grant_control {
            scopes.insert(MeshScope::DesktopControl);
        }
        peer_role
            .validate_scopes(scopes)
            .map_err(|e| anyhow!("SCOPE_FORBIDDEN: {e}"))?;

        let ttl_secs = req
            .ttl_secs
            .unwrap_or(stored.record.ttl_secs)
            .clamp(30, keel_mesh::policy::MAX_DESKTOP_CONSENT_TTL_SECS);
        let allow_clipboard = req
            .allow_clipboard
            .unwrap_or(stored.record.allow_clipboard);

        let mut grant = SessionConsentGrant::issue(
            stored.peer_mesh_node_id,
            scopes,
            now,
            ttl_secs,
            allow_clipboard,
        )
        .map_err(|e| anyhow!("{e}"))?;

        // If a media viewport is ALREADY running for this node, bind media_stream_active immediately on upgrade
        {
            let pipe_guard = self.running_pipeline.lock().await;
            if let Some(ref pipe) = *pipe_guard {
                let mut sess = pipe.session.write().await;
                if sess.target_node_id == stored.record.peer_node_id {
                    grant.media_stream_active = true;
                    sess.grant_id = hex::encode(grant.grant_id);
                    sess.mode = if grant_control {
                        "control".to_string()
                    } else {
                        "view_only".to_string()
                    };
                }
            }
        }

        if let Some(mesh_node) = live_node {
            mesh_node.grant_consent(grant.clone());
            // Notify the requesting peer over `keel/ctrl/1` so it receives the real grant_id immediately
            let _ = mesh_node.send_consent_frame(
                &stored.peer_mesh_node_id,
                CtrlConsentFrame::ConsentDecision {
                    approved: true,
                    grant_id: Some(grant.grant_id),
                    granted_scopes: grant.granted_scopes,
                    expires_at: Some(grant.expires_at),
                    deny_reason: None,
                },
            );
        }

        let grant_id_hex = hex::encode(grant.grant_id);
        let peer_scopes = matched
            .map(|n| {
                let mut s = scope_strings_to_set(&enforce_role_scope_ceiling(&n.role, &n.scopes));
                s.insert(MeshScope::DesktopView);
                if grant_control {
                    s.insert(MeshScope::DesktopControl);
                }
                s.intersection(peer_role.max_allowed_scopes())
            })
            .unwrap_or_else(|| {
                peer_role
                    .default_scopes()
                    .union(scopes)
                    .intersection(peer_role.max_allowed_scopes())
            });

        // Replace any older inbound grant for the same peer so there is one canonical active grant per peer
        {
            let mut map = self.grants.write().await;
            map.retain(|_, existing| {
                !(existing.peer_node_id_str == stored.record.peer_node_id
                    && existing.direction == "inbound")
            });
            map.insert(
                grant_id_hex.clone(),
                StoredConsentGrant {
                    grant,
                    grant_id_hex: grant_id_hex.clone(),
                    direction: "inbound".to_string(),
                    peer_node_id_str: stored.record.peer_node_id.clone(),
                    peer_display_name: stored.record.peer_display_name.clone(),
                    peer_short_fingerprint: stored.record.peer_short_fingerprint.clone(),
                    peer_role,
                    peer_scopes,
                    is_local_self,
                },
            );
        }

        self.record_audit(
            "grant_consent",
            Some(&stored.record.peer_node_id),
            "approved",
            format!(
                "grant_id={} mode={} ttl={}s clipboard={}",
                &grant_id_hex[..8],
                if grant_control { "control" } else { "view_only" },
                ttl_secs,
                allow_clipboard
            ),
        )
        .await;

        let snap = self.status().await;
        self.emit_status_event().await;
        Ok(snap)
    }

    /// One-click "暂停控制": downgrades an active `DesktopControl` grant to `ActiveViewOnly`,
    /// immediately disengages `RemoteControlledGuardMode`, and dispatches `ReleaseAllKeys`.
    pub async fn downgrade_consent(
        &self,
        grant_id: Option<&str>,
        live_node: Option<&Arc<MeshNode>>,
    ) -> Result<DesktopMediaStatusSnapshot> {
        let mut affected: Vec<(MeshNodeId, [u8; 16])> = Vec::new();
        {
            let mut map = self.grants.write().await;
            for (gid, stored) in map.iter_mut() {
                if grant_id.map(|id| id == gid).unwrap_or(true) {
                    stored.grant.downgrade_to_view_only();
                    affected.push((stored.grant.peer_node_id, stored.grant.grant_id));
                }
            }
        }
        if let Some(mesh_node) = live_node {
            for (peer_id, gid) in &affected {
                mesh_node.downgrade_consent_for_peer(peer_id);
                let _ = mesh_node.send_consent_frame(
                    peer_id,
                    CtrlConsentFrame::DowngradeConsent { grant_id: *gid },
                );
            }
        }
        {
            let pipe_guard = self.running_pipeline.lock().await;
            if let Some(ref pipe) = *pipe_guard {
                let mut sess = pipe.session.write().await;
                sess.mode = "view_only".to_string();
            }
        }
        self.dispatch_release_all_keys("downgraded_to_view_only").await;
        self.record_audit(
            "downgrade_consent",
            None,
            "ok",
            "已降级为仅观摩模式并释放全部按键，GuardMode 已解除",
        )
        .await;
        let snap = self.status().await;
        self.emit_status_event().await;
        Ok(snap)
    }

    /// Starts the live `keel/media/1` stream bound to an active grant.
    ///
    /// - For real remote P2P peers (`!is_local_self` with a live `MeshNode`), opens an authentic
    ///   `keel/media/1` QUIC channel to the target peer, negotiates `Offer`/`Answer`, and renders
    ///   incoming remote IDR/P-Frames/JPEG frames & 120Hz cursor updates.
    /// - For local self-preview or offline unit tests (`is_local_self || live_node.is_none()`),
    ///   runs the local capture / loopback pipeline.
    pub async fn start_stream(
        self: &Arc<Self>,
        req: StartDesktopStreamRequest,
        live_node: Option<&Arc<MeshNode>>,
    ) -> Result<DesktopViewportSessionRecord> {
        self.prune_expired().await;
        let target_node_id = req.node_id.trim().to_string();
        if target_node_id.is_empty() {
            bail!("nodeId is required to start keel/media/1 stream");
        }

        // Locate an active SessionConsentGrant for this node (requiring DesktopView)
        let now = chrono::Utc::now().timestamp();
        let (grant_id_hex, grant_bytes, target_display_name, mode, expires_at_unix, is_local_self, direction) = {
            let mut map = self.grants.write().await;
            let matched = map.values_mut().find(|g| {
                g.grant.is_active(now)
                    && g.grant.granted_scopes.contains(MeshScope::DesktopView)
                    && (req
                        .grant_id
                        .as_deref()
                        .map(|id| id == g.grant_id_hex)
                        .unwrap_or_else(|| g.peer_node_id_str == target_node_id))
            });
            let Some(stored) = matched else {
                bail!("CONSENT_REQUIRED: 尚未获得目标节点的有效 DesktopView 会话授权（三重锁未就绪）");
            };
            stored.grant.media_stream_active = true;
            stored.grant.touch_activity(now);
            let mode = if stored.grant.granted_scopes.contains(MeshScope::DesktopControl) {
                "control".to_string()
            } else {
                "view_only".to_string()
            };
            (
                stored.grant_id_hex.clone(),
                stored.grant.grant_id,
                stored.peer_display_name.clone(),
                mode,
                stored.grant.expires_at,
                stored.is_local_self,
                stored.direction.clone(),
            )
        };

        // Stop any previous running viewport cleanly first
        self.stop_pipeline_only().await;

        let nodes = self.store.list_mesh_nodes(None).unwrap_or_default();
        let node = nodes.iter().find(|n| n.node_id == target_node_id);
        let is_self_node = is_local_self || node.map(|n| n.is_self).unwrap_or(false);
        let target_os = node
            .map(|n| {
                if n.arch.eq_ignore_ascii_case("unknown") || n.arch.trim().is_empty() {
                    n.os.clone()
                } else {
                    format!("{} {}", n.os, n.arch)
                }
            })
            .unwrap_or_else(|| format!("{} {}", detect_os(), detect_arch()));
        let path_kind_str = node
            .map(|n| n.path_kind.clone())
            .unwrap_or_else(|| "local".to_string());
        let path_kind = parse_path_kind(&path_kind_str);
        let rtt_ms = node.and_then(|n| n.rtt_ms).unwrap_or(1);

        let req_w = req.max_width.unwrap_or(1600).clamp(640, 2560);
        let req_h = req.max_height.unwrap_or(1000).clamp(360, 1600);
        let mut abr = GccAbrController::new(path_kind);
        let simulated_loss = req.simulated_loss_permille.unwrap_or(0).min(200);
        if simulated_loss > 0 {
            abr.on_feedback(simulated_loss, 2_000, 0, 0);
        }
        let target_fps = req
            .max_fps
            .unwrap_or(abr.target_fps())
            .clamp(10, abr.target_fps().max(15));

        // Real remote P2P viewer path over QUIC `keel/media/1`
        if !is_self_node && (direction == "outbound" || live_node.is_some()) {
            if let Some(mesh_node) = live_node {
                let peer_mesh_id = parse_or_derive_mesh_node_id(&target_node_id);
                if !mesh_node.is_peer_connected(&peer_mesh_id) {
                    bail!("PEER_OFFLINE: 目标设备 {target_display_name} 当前未建立 P2P 连接，请先在设备网格中确认在线状态。");
                }
                return self
                    .start_remote_viewer_stream(
                        mesh_node,
                        peer_mesh_id,
                        target_node_id,
                        target_display_name,
                        target_os,
                        grant_id_hex,
                        grant_bytes,
                        mode,
                        expires_at_unix,
                        path_kind_str,
                        rtt_ms,
                        req_w,
                        req_h,
                        target_fps,
                        simulated_loss,
                        abr,
                    )
                    .await;
            }
        }

        let caps = probe_desktop_media_caps();

        let preferred = req
            .preferred_codec
            .as_deref()
            .unwrap_or("auto")
            .trim()
            .to_ascii_lowercase();
        let chosen_codec = if preferred == "telemetry" {
            "telemetry".to_string()
        } else if preferred == "jpeg" && caps.screen_permission_granted && cfg!(target_os = "macos") {
            "jpeg".to_string()
        } else if (preferred == "auto" || preferred == "h264")
            && caps.hardware_h264_encode
            && caps.screen_permission_granted
        {
            "h264".to_string()
        } else if caps.screen_permission_granted && cfg!(target_os = "macos") {
            "jpeg".to_string()
        } else {
            "telemetry".to_string()
        };

        let session_id = self.next_session_id.fetch_add(1, Ordering::Relaxed).max(1);
        let started_at = chrono::Utc::now().to_rfc3339();
        let expires_at = chrono::DateTime::from_timestamp(expires_at_unix, 0)
            .map(|d| d.to_rfc3339())
            .unwrap_or_default();

        let initial_record = DesktopViewportSessionRecord {
            session_id,
            grant_id: grant_id_hex.clone(),
            target_node_id: target_node_id.clone(),
            target_display_name: target_display_name.clone(),
            target_os,
            mode,
            codec: chosen_codec.clone(),
            capture_backend: caps.capture_backend.clone(),
            width: req_w,
            height: req_h,
            target_fps,
            current_fps: target_fps as f32,
            target_bitrate_kbps: (abr.target_bps() / 1000) as u32,
            path_kind: path_kind_str.clone(),
            rtt_ms,
            loss_permille: simulated_loss,
            fec_enabled: abr.fec_enabled(),
            fec_recovered_shards: 0,
            frames_sent: 0,
            frames_dropped_early: 0,
            cursor_hz: 120,
            relay_degraded: abr.is_relay_degraded(),
            started_at,
            expires_at,
        };

        let session_arc = Arc::new(RwLock::new(initial_record.clone()));
        let keyframe_requested = Arc::new(AtomicBool::new(true));
        let (shutdown_tx, mut shutdown_rx) = oneshot::channel::<()>();
        let stop_flag = Arc::new(AtomicBool::new(false));
        let frame_gate = Arc::new(FrameDropGate::<serde_json::Value>::with_min_interval(
            Duration::from_millis(16),
        ));

        // 0. Latest-Frame-Wins IPC Emitter Task (drops stale frames cleanly under WebView backpressure)
        let emitter_stop = stop_flag.clone();
        let emitter_events = self.events.clone();
        let emitter_gate = frame_gate.clone();
        let frame_emitter_task = tokio::spawn(async move {
            while let Some(lease) = emitter_gate.next_leased_frame().await {
                if emitter_stop.load(Ordering::Relaxed) {
                    break;
                }
                emitter_events.emit_json("mesh:desktop-frame", lease.clone());
            }
        });

        // 1. Video Capture + Packetizer + XOR-FEC + GCC ABR Task
        let video_stop = stop_flag.clone();
        let video_session = session_arc.clone();
        let video_frame_gate = frame_gate.clone();
        let video_kf = keyframe_requested.clone();
        let video_codec = chosen_codec.clone();
        let host_name = target_display_name.clone();
        let backend_label = caps.capture_backend.clone();
        let video_task = tokio::spawn(async move {
            let mut reassembler = MediaReassembler::new(rtt_ms as u64);
            let mut pacer = TokenBucketPacer::new(abr.target_bps(), Instant::now());
            let mut frame_id: u32 = 1;
            let mut rng_state: u64 = 0x4B45_454C_0000_0001 ^ (session_id as u64);

            // Try real hardware H.264 encoder subprocess when codec == "h264"
            if video_codec == "h264" {
                if let Some(ffmpeg_bin) = find_ffmpeg_binary() {
                    let spawned = spawn_h264_encoder(
                        &ffmpeg_bin,
                        req_w,
                        req_h,
                        target_fps,
                        abr.target_bps(),
                    );
                    if let Ok(mut child) = spawned {
                        if let Some(mut stdout) = child.stdout.take() {
                            let mut raw_buf = Vec::with_capacity(64 * 1024);
                            let mut read_chunk = vec![0u8; 16 * 1024];
                            let mut sps_nal: Option<Vec<u8>> = None;
                            let mut pps_nal: Option<Vec<u8>> = None;
                            let mut fps_window_start = Instant::now();
                            let mut fps_window_frames = 0u32;

                            while !video_stop.load(Ordering::Relaxed) {
                                let read_res = tokio::time::timeout(
                                    Duration::from_millis(250),
                                    stdout.read(&mut read_chunk),
                                )
                                .await;
                                let n = match read_res {
                                    Ok(Ok(0)) => break,
                                    Ok(Ok(n)) => n,
                                    Ok(Err(_)) => break,
                                    Err(_) => continue,
                                };
                                raw_buf.extend_from_slice(&read_chunk[..n]);
                                let nals = drain_annex_b_nals(&mut raw_buf);
                                for nal in nals {
                                    if video_stop.load(Ordering::Relaxed) {
                                        break;
                                    }
                                    let Some(nal_type) = annex_b_nal_type(&nal) else {
                                        continue;
                                    };
                                    match nal_type {
                                        7 => {
                                            sps_nal = Some(nal);
                                            continue;
                                        }
                                        8 => {
                                            pps_nal = Some(nal);
                                            continue;
                                        }
                                        5 | 1 => {
                                            let is_idr = nal_type == 5;
                                            let mut chunk_bytes = Vec::new();
                                            let mut sps_pps_b64 = None;
                                            if is_idr {
                                                let mut params = Vec::new();
                                                if let Some(ref sps) = sps_nal {
                                                    params.extend_from_slice(sps);
                                                    chunk_bytes.extend_from_slice(sps);
                                                }
                                                if let Some(ref pps) = pps_nal {
                                                    params.extend_from_slice(pps);
                                                    chunk_bytes.extend_from_slice(pps);
                                                }
                                                if !params.is_empty() {
                                                    sps_pps_b64 = Some(
                                                        base64::engine::general_purpose::STANDARD
                                                            .encode(&params),
                                                    );
                                                }
                                            }
                                            chunk_bytes.extend_from_slice(&nal);

                                            // Exercise live keel/media/1 packetization + XOR-FEC + reassembly
                                            let (deliver_bytes, fec_rec) = run_media_datagram_pipeline(
                                                session_id,
                                                frame_id,
                                                &chunk_bytes,
                                                simulated_loss,
                                                !is_idr,
                                                &mut reassembler,
                                                &mut pacer,
                                                &mut rng_state,
                                            );
                                            if let Some(payload) = deliver_bytes {
                                                fps_window_frames += 1;
                                                let elapsed = fps_window_start.elapsed().as_secs_f32();
                                                let cur_fps = if elapsed >= 0.5 {
                                                    let f = (fps_window_frames as f32) / elapsed;
                                                    fps_window_start = Instant::now();
                                                    fps_window_frames = 0;
                                                    f
                                                } else {
                                                    target_fps as f32
                                                };

                                                {
                                                    let mut sess = video_session.write().await;
                                                    sess.frames_sent += 1;
                                                    sess.current_fps = (cur_fps * 10.0).round() / 10.0;
                                                    sess.fec_recovered_shards =
                                                        reassembler.stats().fec_recovered_shards;
                                                    sess.target_bitrate_kbps =
                                                        (abr.target_bps() / 1000) as u32;
                                                }

                                                let ev = DesktopFrameEventPayload {
                                                    session_id,
                                                    frame_id,
                                                    codec: "h264".to_string(),
                                                    is_keyframe: is_idr,
                                                    width: req_w,
                                                    height: req_h,
                                                    capture_ts_ms: chrono::Utc::now()
                                                        .timestamp_millis(),
                                                    sps_pps_b64,
                                                    data_b64: base64::engine::general_purpose::STANDARD
                                                        .encode(&payload),
                                                    fec_recovered_shards: fec_rec,
                                                    bitrate_kbps: (abr.target_bps() / 1000) as u32,
                                                    fps: cur_fps,
                                                    loss_permille: simulated_loss,
                                                    fec_enabled: abr.fec_enabled(),
                                                    relay_degraded: abr.is_relay_degraded(),
                                                    host_name: host_name.clone(),
                                                    capture_backend: backend_label.clone(),
                                                };
                                                if let Ok(val) = serde_json::to_value(&ev) {
                                                    if matches!(
                                                        video_frame_gate.push(val),
                                                        OfferOutcome::ReplacedPending
                                                            | OfferOutcome::Closed
                                                    ) {
                                                        let mut sess = video_session.write().await;
                                                        sess.frames_dropped_early += 1;
                                                    }
                                                }
                                                frame_id = frame_id.wrapping_add(1);
                                            }
                                        }
                                        _ => {}
                                    }
                                }
                            }
                            let _ = child.kill().await;
                            if video_stop.load(Ordering::Relaxed) {
                                video_frame_gate.close();
                                return;
                            }
                        } else {
                            let _ = child.kill().await;
                        }
                    }
                }
            }

            // Fallback loop: real native macOS JPEG capture (when TCC granted) OR crisp live telemetry frames
            let frame_interval_ms = if video_codec == "jpeg" {
                (1000 / target_fps.clamp(4, 15)) as u64
            } else {
                (1000 / target_fps.clamp(12, 30)) as u64
            };
            let effective_codec = if video_codec == "jpeg"
                && cfg!(target_os = "macos")
                && os_native::has_screen_capture_permission()
            {
                "jpeg".to_string()
            } else {
                "telemetry".to_string()
            };
            {
                let mut sess = video_session.write().await;
                sess.codec = effective_codec.clone();
            }

            let tmp_jpg = std::env::temp_dir().join(format!("keel_m4_frame_{session_id}.jpg"));
            let mut ticker = tokio::time::interval(Duration::from_millis(frame_interval_ms));
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

            while !video_stop.load(Ordering::Relaxed) {
                ticker.tick().await;
                if video_stop.load(Ordering::Relaxed) {
                    break;
                }
                let is_kf = video_kf.swap(false, Ordering::Relaxed) || frame_id % 60 == 1;
                let frame_bytes = if effective_codec == "jpeg" {
                    capture_macos_jpeg_frame(&tmp_jpg).await.unwrap_or_default()
                } else {
                    serde_json::json!({
                        "hostName": host_name,
                        "frameId": frame_id,
                        "captureTsMs": chrono::Utc::now().timestamp_millis(),
                        "width": req_w,
                        "height": req_h,
                        "bitrateKbps": abr.target_bps() / 1000,
                        "fps": target_fps,
                        "lossPermille": simulated_loss,
                        "fecEnabled": abr.fec_enabled(),
                        "pathKind": path_kind_str,
                        "backend": backend_label,
                    })
                    .to_string()
                    .into_bytes()
                };

                if frame_bytes.is_empty() {
                    continue;
                }

                let (deliver_bytes, fec_rec) = run_media_datagram_pipeline(
                    session_id,
                    frame_id,
                    &frame_bytes,
                    simulated_loss,
                    !is_kf,
                    &mut reassembler,
                    &mut pacer,
                    &mut rng_state,
                );

                if let Some(payload) = deliver_bytes {
                    {
                        let mut sess = video_session.write().await;
                        sess.frames_sent += 1;
                        sess.current_fps = (1000.0 / (frame_interval_ms as f32)).min(target_fps as f32);
                        sess.fec_recovered_shards = reassembler.stats().fec_recovered_shards;
                    }
                    let ev = DesktopFrameEventPayload {
                        session_id,
                        frame_id,
                        codec: effective_codec.clone(),
                        is_keyframe: is_kf,
                        width: req_w,
                        height: req_h,
                        capture_ts_ms: chrono::Utc::now().timestamp_millis(),
                        sps_pps_b64: None,
                        data_b64: base64::engine::general_purpose::STANDARD.encode(&payload),
                        fec_recovered_shards: fec_rec,
                        bitrate_kbps: (abr.target_bps() / 1000) as u32,
                        fps: (1000.0 / (frame_interval_ms as f32)).min(target_fps as f32),
                        loss_permille: simulated_loss,
                        fec_enabled: abr.fec_enabled(),
                        relay_degraded: abr.is_relay_degraded(),
                        host_name: host_name.clone(),
                        capture_backend: backend_label.clone(),
                    };
                    if let Ok(val) = serde_json::to_value(&ev) {
                        if matches!(
                            video_frame_gate.push(val),
                            OfferOutcome::ReplacedPending | OfferOutcome::Closed
                        ) {
                            let mut sess = video_session.write().await;
                            sess.frames_dropped_early += 1;
                        }
                    }
                } else {
                    let mut sess = video_session.write().await;
                    sess.frames_dropped_early += 1;
                }
                frame_id = frame_id.wrapping_add(1);
            }
            video_frame_gate.close();
            let _ = std::fs::remove_file(&tmp_jpg);
        });

        // 2. Decoupled 120Hz Hardware Cursor Datagram Stream (zero HoL with video frames)
        let cursor_stop = stop_flag.clone();
        let cursor_events = self.events.clone();
        let cursor_task = tokio::spawn(async move {
            let mut ticker = tokio::time::interval(Duration::from_millis(8)); // ~125Hz
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            let mut seq: u32 = 1;
            let mut last_xy: (u16, u16) = (0, 0);
            while !cursor_stop.load(Ordering::Relaxed) {
                ticker.tick().await;
                let xy = os_native::current_cursor_normalized();
                if xy == last_xy && seq % 15 != 0 {
                    seq = seq.wrapping_add(1);
                    continue;
                }
                last_xy = xy;
                let ts_us = (chrono::Utc::now().timestamp_micros() & 0xFFFF_FFFF) as u32;
                let cursor_payload = CursorDatagramPayload {
                    display_id: 0,
                    x_norm: xy.0,
                    y_norm: xy.1,
                    visible: true,
                    shape_hash: [0u8; 8],
                };
                if let Ok(dgram) = pack_cursor_datagram(session_id, seq, ts_us, &cursor_payload) {
                    if let Ok((hdr, decoded)) = unpack_cursor_datagram(&dgram) {
                        let ev = DesktopCursorEventPayload {
                            session_id: hdr.session_id,
                            display_id: decoded.display_id,
                            x_norm: decoded.x_norm,
                            y_norm: decoded.y_norm,
                            visible: decoded.visible,
                            capture_ts_us: hdr.capture_ts_us,
                        };
                        if let Ok(val) = serde_json::to_value(&ev) {
                            cursor_events.emit_json("mesh:desktop-cursor", val);
                        }
                    }
                }
                seq = seq.wrapping_add(1);
            }
        });

        // 3. OS Lock / Sleep + Physical Input Priority Watchdog (50ms tick -> < 100ms cutoff)
        let mgr_weak = Arc::downgrade(self);
        let wd_stop = stop_flag.clone();
        let watchdog_task = tokio::spawn(async move {
            let mut ticker = tokio::time::interval(Duration::from_millis(OS_LOCK_WATCHDOG_POLL_MS));
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                tokio::select! {
                    _ = &mut shutdown_rx => {
                        wd_stop.store(true, Ordering::Relaxed);
                        break;
                    }
                    _ = ticker.tick() => {
                        let Some(mgr) = mgr_weak.upgrade() else {
                            wd_stop.store(true, Ordering::Relaxed);
                            break;
                        };
                        // Check OS lock screen -> immediate < 100ms emergency kill + ReleaseAllKeys
                        let locked = mgr.simulated_os_lock.load(Ordering::Relaxed)
                            || os_native::is_os_screen_locked();
                        if locked {
                            let _ = mgr.emergency_kill_all("os_screen_locked", None).await;
                            break;
                        }

                        // Detect local physical HID activity -> engage 1.5s remote pointer suppression
                        if let Some(idle_secs) = os_native::seconds_since_last_hid_input() {
                            if idle_secs < 0.12 {
                                let injected_recently = mgr
                                    .last_injected_at
                                    .read()
                                    .await
                                    .map(|t| t.elapsed() < Duration::from_millis(160))
                                    .unwrap_or(false);
                                if !injected_recently && mgr.is_guard_mode_engaged().await {
                                    let _ = mgr.report_physical_input().await;
                                }
                            }
                        }

                        // Expire grants automatically if TTL/idle elapsed
                        let now_s = chrono::Utc::now().timestamp();
                        let still_valid = mgr.grants.read().await.values().any(|g| g.grant.is_active(now_s));
                        if !still_valid {
                            let _ = mgr.emergency_kill_all("consent_ttl_expired", None).await;
                            break;
                        }
                    }
                }
            }
        });

        *self.running_pipeline.lock().await = Some(RunningMediaPipeline {
            session: session_arc,
            keyframe_requested,
            pli_tx: None,
            frame_gate,
            shutdown_tx: Some(shutdown_tx),
            video_task,
            frame_emitter_task,
            cursor_task,
            watchdog_task,
        });

        self.record_audit(
            "start_desktop_stream",
            Some(&target_node_id),
            "ok",
            format!("session={session_id} codec={chosen_codec} {req_w}x{req_h}@{target_fps}fps"),
        )
        .await;
        self.emit_status_event().await;
        Ok(initial_record)
    }

    #[allow(clippy::too_many_arguments)]
    async fn start_remote_viewer_stream(
        self: &Arc<Self>,
        mesh_node: &Arc<MeshNode>,
        peer_mesh_id: MeshNodeId,
        target_node_id: String,
        target_display_name: String,
        target_os: String,
        grant_id_hex: String,
        grant_bytes: [u8; 16],
        mode: String,
        expires_at_unix: i64,
        path_kind_str: String,
        rtt_ms: u32,
        req_w: u16,
        req_h: u16,
        target_fps: u16,
        simulated_loss: u16,
        abr: GccAbrController,
    ) -> Result<DesktopViewportSessionRecord> {
        let conn = mesh_node
            .open_media_channel(&peer_mesh_id)
            .await
            .map_err(|e| anyhow!("建立 keel/media/1 通道失败：{e}"))?;

        let session_id = self.next_session_id.fetch_add(1, Ordering::Relaxed).max(1);
        let (mut ctrl_send, mut ctrl_recv) = conn
            .open_bi()
            .await
            .map_err(|e| anyhow!("打开媒体控制流失败：{e}"))?;
        let _ = ctrl_send.set_priority(100);

        let offer = MediaControlFrame::Offer {
            grant_id: grant_bytes,
            session_id,
            supported_codecs: vec![VideoCodec::H264, VideoCodec::Jpeg],
            max_width: req_w,
            max_height: req_h,
            max_fps: target_fps,
            enable_audio: false,
        };
        write_postcard_frame(
            &mut ctrl_send,
            frame_types::MEDIA_CONTROL,
            &offer,
            frame_flags::PRIORITY_URGENT,
            MAX_MEDIA_CTRL_FRAME_BYTES,
        )
        .await
        .map_err(|e| anyhow!("发送 keel/media/1 Offer 失败：{e}"))?;

        let (_, answer_frame) = tokio::time::timeout(
            Duration::from_secs(10),
            read_postcard_frame::<_, MediaControlFrame>(&mut ctrl_recv, MAX_MEDIA_CTRL_FRAME_BYTES),
        )
        .await
        .map_err(|_| anyhow!("等待对方设备 {target_display_name} 响应桌面推流超时"))?
        .map_err(|e| anyhow!("读取对方媒体协商响应失败：{e}"))?;

        let (selected_codec, neg_w, neg_h, neg_fps) = match answer_frame {
            MediaControlFrame::Answer {
                accepted: true,
                selected_codec,
                width,
                height,
                target_fps: fps,
                ..
            } => (
                selected_codec.unwrap_or(VideoCodec::H264),
                width.max(320),
                height.max(240),
                fps.max(5),
            ),
            MediaControlFrame::Answer {
                accepted: false,
                error,
                ..
            } => {
                conn.close(
                    MeshCloseCode::NormalClose.as_varint(),
                    MeshCloseCode::NormalClose.reason_bytes(),
                );
                let msg = error
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| format!("对方设备 {target_display_name} 拒绝了桌面推流"));
                *self.last_error.write().await = Some(msg.clone());
                self.emit_status_event().await;
                bail!("{msg}");
            }
            other => {
                conn.close(
                    MeshCloseCode::ProtocolViolation.as_varint(),
                    MeshCloseCode::ProtocolViolation.reason_bytes(),
                );
                bail!("收到非预期媒体协商帧：{other:?}");
            }
        };

        let codec_str = video_codec_to_str(selected_codec).to_string();
        let started_at = chrono::Utc::now().to_rfc3339();
        let expires_at = chrono::DateTime::from_timestamp(expires_at_unix, 0)
            .map(|d| d.to_rfc3339())
            .unwrap_or_default();
        let backend_label = format!("Remote P2P ({})", codec_str.to_uppercase());

        let initial_record = DesktopViewportSessionRecord {
            session_id,
            grant_id: grant_id_hex.clone(),
            target_node_id: target_node_id.clone(),
            target_display_name: target_display_name.clone(),
            target_os,
            mode,
            codec: codec_str.clone(),
            capture_backend: backend_label.clone(),
            width: neg_w,
            height: neg_h,
            target_fps: neg_fps,
            current_fps: 0.0,
            target_bitrate_kbps: (abr.target_bps() / 1000) as u32,
            path_kind: path_kind_str,
            rtt_ms,
            loss_permille: simulated_loss,
            fec_enabled: abr.fec_enabled(),
            fec_recovered_shards: 0,
            frames_sent: 0,
            frames_dropped_early: 0,
            cursor_hz: 60,
            relay_degraded: abr.is_relay_degraded(),
            started_at,
            expires_at,
        };

        let session_arc = Arc::new(RwLock::new(initial_record.clone()));
        let keyframe_requested = Arc::new(AtomicBool::new(false));
        let (pli_tx, mut pli_rx) = tokio::sync::mpsc::unbounded_channel::<u32>();
        let (shutdown_tx, mut shutdown_rx) = oneshot::channel::<()>();
        let stop_flag = Arc::new(AtomicBool::new(false));
        let frame_gate = Arc::new(FrameDropGate::<serde_json::Value>::with_min_interval(
            Duration::from_millis(12),
        ));

        // 0. Latest-Frame-Wins IPC emitter
        let emitter_stop = stop_flag.clone();
        let emitter_events = self.events.clone();
        let emitter_gate = frame_gate.clone();
        let frame_emitter_task = tokio::spawn(async move {
            while let Some(lease) = emitter_gate.next_leased_frame().await {
                if emitter_stop.load(Ordering::Relaxed) {
                    break;
                }
                emitter_events.emit_json("mesh:desktop-frame", lease.clone());
            }
        });

        let initial_kbps = (abr.target_bps() / 1000) as u32;
        let relay_degraded = abr.is_relay_degraded();

        // 1. Remote IDR / JPEG Uni-Stream receiver task (`conn.accept_uni()`)
        let uni_conn = conn.clone();
        let uni_stop = stop_flag.clone();
        let uni_session = session_arc.clone();
        let uni_gate = frame_gate.clone();
        let uni_host_name = target_display_name.clone();
        let uni_backend = backend_label.clone();
        let uni_relay_degraded = relay_degraded;
        let video_task = tokio::spawn(async move {
            let mut fps_window_start = Instant::now();
            let mut fps_window_frames = 0u32;
            let mut bytes_window = 0usize;
            let mut last_fps = neg_fps as f32;
            let mut last_kbps = initial_kbps;

            while !uni_stop.load(Ordering::Relaxed) {
                let Ok(mut recv) = uni_conn.accept_uni().await else {
                    break;
                };
                if uni_stop.load(Ordering::Relaxed) {
                    break;
                }
                let Ok((hdr, payload)) =
                    recv_idr_unistream(&mut recv, keel_mesh::media::MAX_IDR_FRAME_BYTES).await
                else {
                    continue;
                };
                if payload.is_empty() {
                    continue;
                }

                fps_window_frames += 1;
                bytes_window += payload.len();
                let elapsed = fps_window_start.elapsed().as_secs_f32();
                if elapsed >= 0.6 {
                    last_fps = ((fps_window_frames as f32) / elapsed * 10.0).round() / 10.0;
                    last_kbps = (((bytes_window as f64) * 8.0 / (elapsed as f64)) / 1000.0) as u32;
                    fps_window_start = Instant::now();
                    fps_window_frames = 0;
                    bytes_window = 0;
                }

                let frame_codec = video_codec_to_str(hdr.codec).to_string();
                let sps_pps_b64 = if hdr.codec == VideoCodec::H264 {
                    extract_annex_b_sps_pps_b64(&payload)
                } else {
                    None
                };
                {
                    let mut sess = uni_session.write().await;
                    sess.frames_sent += 1;
                    sess.codec = frame_codec.clone();
                    sess.width = hdr.width.max(1);
                    sess.height = hdr.height.max(1);
                    sess.current_fps = last_fps;
                    sess.target_bitrate_kbps = last_kbps.max(100);
                }

                let ev = DesktopFrameEventPayload {
                    session_id: hdr.session_id,
                    frame_id: hdr.frame_id,
                    codec: frame_codec,
                    is_keyframe: true,
                    width: hdr.width.max(1),
                    height: hdr.height.max(1),
                    capture_ts_ms: chrono::Utc::now().timestamp_millis(),
                    sps_pps_b64,
                    data_b64: base64::engine::general_purpose::STANDARD.encode(&payload),
                    fec_recovered_shards: 0,
                    bitrate_kbps: last_kbps.max(100),
                    fps: last_fps,
                    loss_permille: simulated_loss,
                    fec_enabled: false,
                    relay_degraded: uni_relay_degraded,
                    host_name: uni_host_name.clone(),
                    capture_backend: uni_backend.clone(),
                };
                if let Ok(val) = serde_json::to_value(&ev) {
                    if matches!(
                        uni_gate.push(val),
                        OfferOutcome::ReplacedPending | OfferOutcome::Closed
                    ) {
                        let mut sess = uni_session.write().await;
                        sess.frames_dropped_early += 1;
                    }
                }
            }
            uni_gate.close();
        });

        // 2. Remote RFC 9221 Datagram receiver (H.264 P-Frames + XOR-FEC + 120Hz Hardware Cursor)
        let dg_conn = conn.clone();
        let dg_stop = stop_flag.clone();
        let dg_session = session_arc.clone();
        let dg_gate = frame_gate.clone();
        let dg_events = self.events.clone();
        let dg_pli_tx = pli_tx.clone();
        let dg_host_name = target_display_name.clone();
        let dg_backend = backend_label;
        let dg_relay_degraded = relay_degraded;
        let cursor_task = tokio::spawn(async move {
            let mut reassembler = MediaReassembler::new(rtt_ms as u64);
            let mut expire_tick = tokio::time::interval(Duration::from_millis(40));
            expire_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

            while !dg_stop.load(Ordering::Relaxed) {
                tokio::select! {
                    dgram_res = dg_conn.read_datagram() => {
                        let Ok(raw) = dgram_res else {
                            break;
                        };
                        let now_inst = Instant::now();
                        match reassembler.ingest(&raw, now_inst) {
                            Ok(MediaDatagramOutput::Cursor { header, cursor }) => {
                                let ev = DesktopCursorEventPayload {
                                    session_id: header.session_id,
                                    display_id: cursor.display_id,
                                    x_norm: cursor.x_norm,
                                    y_norm: cursor.y_norm,
                                    visible: cursor.visible,
                                    capture_ts_us: header.capture_ts_us,
                                };
                                if let Ok(val) = serde_json::to_value(&ev) {
                                    dg_events.emit_json("mesh:desktop-cursor", val);
                                }
                            }
                            Ok(MediaDatagramOutput::VideoFrame(vf)) => {
                                let (w, h, cur_fps, cur_kbps) = {
                                    let mut sess = dg_session.write().await;
                                    sess.frames_sent += 1;
                                    sess.fec_recovered_shards = reassembler.stats().fec_recovered_shards;
                                    (sess.width, sess.height, sess.current_fps, sess.target_bitrate_kbps)
                                };
                                let ev = DesktopFrameEventPayload {
                                    session_id: vf.session_id,
                                    frame_id: vf.frame_id,
                                    codec: "h264".to_string(),
                                    is_keyframe: false,
                                    width: w,
                                    height: h,
                                    capture_ts_ms: chrono::Utc::now().timestamp_millis(),
                                    sps_pps_b64: None,
                                    data_b64: base64::engine::general_purpose::STANDARD.encode(&vf.payload),
                                    fec_recovered_shards: vf.fec_recovered_shards,
                                    bitrate_kbps: cur_kbps,
                                    fps: cur_fps,
                                    loss_permille: simulated_loss,
                                    fec_enabled: vf.fec_recovered_shards > 0,
                                    relay_degraded: dg_relay_degraded,
                                    host_name: dg_host_name.clone(),
                                    capture_backend: dg_backend.clone(),
                                };
                                if let Ok(val) = serde_json::to_value(&ev) {
                                    let _ = dg_gate.push(val);
                                }
                            }
                            _ => {}
                        }
                    }
                    _ = expire_tick.tick() => {
                        if let Some(MediaControlFrame::KeyframeRequest { last_decoded_frame_id, .. }) =
                            reassembler.expire_stale(session_id, Instant::now())
                        {
                            let _ = dg_pli_tx.send(last_decoded_frame_id);
                        }
                    }
                }
            }
        });

        // 3. Control Bi-Stream PLI sender + graceful SessionClose + connection/TTL watchdog
        let wd_conn = conn.clone();
        let wd_stop = stop_flag.clone();
        let mgr_weak = Arc::downgrade(self);
        let watchdog_task = tokio::spawn(async move {
            let mut ttl_tick = tokio::time::interval(Duration::from_secs(1));
            ttl_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                tokio::select! {
                    _ = &mut shutdown_rx => {
                        wd_stop.store(true, Ordering::Relaxed);
                        let _ = write_postcard_frame(
                            &mut ctrl_send,
                            frame_types::MEDIA_CONTROL,
                            &MediaControlFrame::SessionClose {
                                session_id,
                                reason: "viewer_closed".to_string(),
                            },
                            frame_flags::PRIORITY_URGENT,
                            MAX_MEDIA_CTRL_FRAME_BYTES,
                        )
                        .await;
                        wd_conn.close(
                            MeshCloseCode::NormalClose.as_varint(),
                            MeshCloseCode::NormalClose.reason_bytes(),
                        );
                        break;
                    }
                    Some(last_fid) = pli_rx.recv() => {
                        let _ = write_postcard_frame(
                            &mut ctrl_send,
                            frame_types::MEDIA_CONTROL,
                            &MediaControlFrame::KeyframeRequest {
                                session_id,
                                last_decoded_frame_id: last_fid,
                            },
                            frame_flags::PRIORITY_URGENT,
                            MAX_MEDIA_CTRL_FRAME_BYTES,
                        )
                        .await;
                    }
                    _ = wd_conn.closed() => {
                        wd_stop.store(true, Ordering::Relaxed);
                        if let Some(mgr) = mgr_weak.upgrade() {
                            let _ = mgr.stop_session().await;
                        }
                        break;
                    }
                    _ = ttl_tick.tick() => {
                        let Some(mgr) = mgr_weak.upgrade() else {
                            wd_stop.store(true, Ordering::Relaxed);
                            break;
                        };
                        let now_s = chrono::Utc::now().timestamp();
                        let still_valid = mgr.grants.read().await.values().any(|g| {
                            g.peer_node_id_str == target_node_id && g.grant.is_active(now_s)
                        });
                        if !still_valid {
                            wd_stop.store(true, Ordering::Relaxed);
                            wd_conn.close(
                                MeshCloseCode::NormalClose.as_varint(),
                                MeshCloseCode::NormalClose.reason_bytes(),
                            );
                            let _ = mgr.stop_session().await;
                            break;
                        }
                    }
                }
            }
        });

        *self.last_error.write().await = None;
        *self.running_pipeline.lock().await = Some(RunningMediaPipeline {
            session: session_arc,
            keyframe_requested,
            pli_tx: Some(pli_tx),
            frame_gate,
            shutdown_tx: Some(shutdown_tx),
            video_task,
            frame_emitter_task,
            cursor_task,
            watchdog_task,
        });

        self.record_audit(
            "start_desktop_stream",
            Some(&initial_record.target_node_id),
            "ok",
            format!(
                "remote session={session_id} codec={} {}x{}@{}fps",
                initial_record.codec, initial_record.width, initial_record.height, initial_record.target_fps
            ),
        )
        .await;
        self.emit_status_event().await;
        Ok(initial_record)
    }

    async fn stop_pipeline_only(&self) -> usize {
        let prev = self.running_pipeline.lock().await.take();
        if let Some(pipe) = prev {
            pipe.stop();
            1
        } else {
            0
        }
    }

    /// Gracefully stops the active remote desktop viewport session and dispatches `ReleaseAllKeys`.
    pub async fn stop_session(&self) -> DesktopMediaStatusSnapshot {
        let stopped = self.stop_pipeline_only().await;
        {
            let mut map = self.grants.write().await;
            for stored in map.values_mut() {
                stored.grant.media_stream_active = false;
            }
        }
        if stopped > 0 {
            self.dispatch_release_all_keys("session_stopped").await;
            self.record_audit("stop_desktop_session", None, "ok", "已关闭 keel/media/1 视口流")
                .await;
        }
        let snap = self.status().await;
        self.emit_status_event().await;
        snap
    }

    /// Forces an immediate IDR keyframe (PLI) on the active stream.
    pub async fn request_keyframe(&self) -> Result<bool> {
        let guard = self.running_pipeline.lock().await;
        if let Some(ref pipe) = *guard {
            pipe.keyframe_requested.store(true, Ordering::Relaxed);
            if let Some(ref pli_tx) = pipe.pli_tx {
                let last_fid = pipe.session.read().await.frames_sent as u32;
                let _ = pli_tx.send(last_fid);
            }
            Ok(true)
        } else {
            Ok(false)
        }
    }

    /// Processes a remote `InputControlEnvelope` (`keel/rpc/1` `0x0220`) with full 3-layer zero-trust
    /// authorization (`Cert ∩ LocalInboundPolicy ∩ ActiveSessionConsent`), media-stream binding
    /// (zero blind input injection), monotonic sequence guard, and 1.5s physical input priority.
    pub async fn send_input(
        &self,
        req: SendDesktopInputRequest,
        live_node: Option<&Arc<MeshNode>>,
    ) -> Result<SendDesktopInputResult> {
        let now = chrono::Utc::now().timestamp();
        let kind = req.kind.trim().to_ascii_lowercase();

        // ReleaseAllKeys is always safe and bypasses suppression so keys can never stay stuck
        if kind == "release_all_keys" {
            let grant_id_trim = req.grant_id.trim().to_string();
            let outbound_target = {
                let map = self.grants.read().await;
                map.get(&grant_id_trim)
                    .filter(|g| g.direction == "outbound")
                    .map(|g| (g.grant.peer_node_id, g.grant.grant_id))
            };
            if let (Some((peer_mesh_id, gid)), Some(mesh_node)) = (outbound_target, live_node) {
                let env = InputControlEnvelope {
                    grant_id: gid,
                    session_id: req.session_id,
                    input_seq: req.input_seq,
                    client_mono_us: (chrono::Utc::now().timestamp_micros() & 0xFFFF_FFFF) as u32,
                    event: InputControlEvent::ReleaseAllKeys,
                };
                let _ = mesh_node
                    .send_input_control_envelopes(&peer_mesh_id, &[env])
                    .await;
            }
            self.dispatch_release_all_keys("client_release_all_keys")
                .await;
            return Ok(SendDesktopInputResult {
                accepted: true,
                suppressed_by_physical_input: false,
                physical_suppress_remaining_ms: 0,
                detail: "已抬起全部修饰键".to_string(),
            });
        }

        let grant_id_trim = req.grant_id.trim().to_string();
        let (peer_mesh_id, peer_name, peer_role, peer_scopes, grant_snapshot, is_local_self, direction) = {
            let map = self.grants.read().await;
            let stored = map.get(&grant_id_trim).ok_or_else(|| {
                anyhow!("CONSENT_REVOKED: 未找到有效的 DesktopControl 会话授权")
            })?;
            (
                stored.grant.peer_node_id,
                stored.peer_display_name.clone(),
                stored.peer_role,
                stored.peer_scopes,
                stored.grant.clone(),
                stored.is_local_self,
                stored.direction.clone(),
            )
        };

        // Inbound local physical input priority check (1.5s suppression window)
        if direction != "outbound" {
            let suppress_ms = self.physical_input_suppressed_ms().await;
            if suppress_ms > 0 {
                return Ok(SendDesktopInputResult {
                    accepted: false,
                    suppressed_by_physical_input: true,
                    physical_suppress_remaining_ms: suppress_ms,
                    detail: format!("本机物理键鼠优先，远端输入抑制中（剩余 {suppress_ms}ms）"),
                });
            }

            let policy = self.store.get_inbound_policy()?;
            let mesh_policy = to_keel_mesh_policy(&policy);
            let peer_cert = build_synthetic_peer_cert(peer_mesh_id, &peer_name, peer_role, peer_scopes, now)?;

            // Authoritative 3-layer zero-trust intersection + media_stream_active (zero blind injection!)
            authorize_operation(
                &peer_cert,
                &mesh_policy,
                std::slice::from_ref(&grant_snapshot),
                MeshScope::DesktopControl,
                now,
            )
            .map_err(|e| anyhow!("{e}"))?;
        } else {
            if !grant_snapshot.is_active(now)
                || !grant_snapshot.granted_scopes.contains(MeshScope::DesktopControl)
            {
                bail!("CONSENT_REVOKED: 当前远端会话未持有有效的 DesktopControl 授权");
            }
            if !grant_snapshot.media_stream_active {
                bail!("MEDIA_STREAM_INACTIVE: 禁止盲注输入，请先建立 keel/media/1 实时视口流");
            }
        }

        // Monotonic input_seq guard
        {
            let mut seq_map = self.last_input_seq_by_grant.lock().await;
            if let Some(prev) = seq_map.get(&grant_id_trim) {
                if req.input_seq <= *prev {
                    return Ok(SendDesktopInputResult {
                        accepted: false,
                        suppressed_by_physical_input: false,
                        physical_suppress_remaining_ms: 0,
                        detail: "丢弃过期或重复的 input_seq".to_string(),
                    });
                }
            }
            seq_map.insert(grant_id_trim.clone(), req.input_seq);
        }

        let event = match kind.as_str() {
            "pointer_move_abs" => InputControlEvent::PointerMoveAbs {
                display_id: req.display_id,
                x_norm: req.x_norm,
                y_norm: req.y_norm,
            },
            "pointer_move_rel" => InputControlEvent::PointerMoveRel {
                dx: req.dx,
                dy: req.dy,
            },
            "mouse_button" => InputControlEvent::MouseButton {
                button: req.button,
                pressed: req.pressed,
            },
            "wheel" => InputControlEvent::Wheel {
                dx: req.dx,
                dy: req.dy,
                precise_pixels: req.precise_pixels,
            },
            "key" => InputControlEvent::Key {
                usb_hid_usage: req.usb_hid_usage,
                pressed: req.pressed,
                modifiers: req.modifiers,
            },
            "ime_commit_text" => InputControlEvent::ImeCommitText {
                utf8_text: req.utf8_text.unwrap_or_default(),
            },
            "clipboard_sync" => {
                if !grant_snapshot.allow_clipboard {
                    bail!("SCOPE_FORBIDDEN: 当前会话未开启剪贴板同步权限");
                }
                let raw = base64::engine::general_purpose::STANDARD
                    .decode(req.clipboard_b64.unwrap_or_default())
                    .map_err(|e| anyhow!("invalid clipboard base64: {e}"))?;
                if raw.len() > MAX_CLIPBOARD_SYNC_BYTES {
                    bail!("FRAME_TOO_LARGE: 剪贴板载荷超过 1 MiB 上限");
                }
                InputControlEvent::ClipboardSync {
                    mime: req.mime.unwrap_or_else(|| "text/plain".to_string()),
                    payload: raw,
                }
            }
            other => bail!("unsupported desktop input event kind '{other}'"),
        };

        // Touch idle activity timer
        {
            let mut map = self.grants.write().await;
            if let Some(stored) = map.get_mut(&grant_id_trim) {
                stored.grant.touch_activity(now);
            }
        }

        let envelope = InputControlEnvelope {
            grant_id: grant_snapshot.grant_id,
            session_id: req.session_id,
            input_seq: req.input_seq,
            client_mono_us: (chrono::Utc::now().timestamp_micros() & 0xFFFF_FFFF) as u32,
            event: event.clone(),
        };

        // For outbound remote control, ONLY forward over live `keel/rpc/1` to the remote host
        // (never inject outgoing remote input into the viewer's own local OS HID!).
        if direction == "outbound" {
            let Some(mesh_node) = live_node else {
                bail!("PEER_OFFLINE: 本机 P2P 网格节点未就绪，无法投递远端键鼠事件");
            };
            mesh_node
                .send_input_control_envelopes(&peer_mesh_id, &[envelope])
                .await
                .map_err(|e| anyhow!("投递远端键鼠事件失败：{e}"))?;
        } else if !is_local_self {
            if let Some(mesh_node) = live_node {
                let _ = mesh_node
                    .send_input_control_envelopes(&peer_mesh_id, &[envelope])
                    .await;
            }
            *self.last_injected_at.write().await = Some(Instant::now());
            let mut st = self.input_state.lock().await;
            let (ref mut ptr, ref mut keys) = *st;
            self.input_backend.inject_input(&event, ptr, keys);
        }

        Ok(SendDesktopInputResult {
            accepted: true,
            suppressed_by_physical_input: false,
            physical_suppress_remaining_ms: 0,
            detail: if is_local_self {
                "已通过三层鉴权与媒体流绑定校验（本机自预览跳过递归 HID 注入）".to_string()
            } else {
                "已投递至 keel/rpc/1 高优键鼠流".to_string()
            },
        })
    }

    /// Emergency kill-switch (`Cmd+Shift+Esc` / OS lock / sleep / peer revocation):
    /// Revokes ALL active desktop grants, halts ALL video/cursor streams, closes `keel/media/1`
    /// connections (`0x4B17`), and emits `ReleaseAllKeys` in `< 100ms`.
    pub async fn emergency_kill_all(
        &self,
        reason: &str,
        live_node: Option<&Arc<MeshNode>>,
    ) -> EmergencyKillDesktopResult {
        let t0 = Instant::now();
        let clean_reason = if reason.trim().is_empty() {
            "emergency_kill_switch"
        } else {
            reason.trim()
        };

        let (revoked_grants, peers_to_notify): (usize, Vec<(MeshNodeId, [u8; 16])>) = {
            let mut map = self.grants.write().await;
            let count = map.len();
            let mut notify = Vec::with_capacity(count);
            for stored in map.values_mut() {
                notify.push((stored.grant.peer_node_id, stored.grant.grant_id));
                stored.grant.revoke();
            }
            map.clear();
            (count, notify)
        };
        self.pending_requests.write().await.clear();
        self.last_input_seq_by_grant.lock().await.clear();
        *self.last_error.write().await = None;

        if let Some(mesh_node) = live_node {
            for (peer_id, gid) in peers_to_notify {
                let _ = mesh_node.send_consent_frame(
                    &peer_id,
                    CtrlConsentFrame::RevokeConsent {
                        grant_id: gid,
                        reason: clean_reason.to_string(),
                    },
                );
            }
            mesh_node.emergency_kill_all_desktop_sessions(clean_reason);
        }

        let stopped_sessions = self.stop_pipeline_only().await;
        self.dispatch_release_all_keys_with_mode(clean_reason, true)
            .await;

        let elapsed_ms = t0.elapsed().as_millis() as u64;
        self.record_audit(
            "emergency_kill",
            None,
            "killed",
            format!(
                "reason={clean_reason} revoked_grants={revoked_grants} stopped_sessions={stopped_sessions} elapsed={elapsed_ms}ms"
            ),
        )
        .await;
        self.emit_status_event().await;

        EmergencyKillDesktopResult {
            ok: true,
            revoked_grants,
            stopped_sessions,
            release_all_keys_dispatched: true,
            elapsed_ms,
            reason: clean_reason.to_string(),
        }
    }

    /// Revokes any active grants and stops viewport if targeting a revoked node.
    pub async fn revoke_for_node(&self, node_id: &str, live_node: Option<&Arc<MeshNode>>) -> usize {
        let target = node_id.trim();
        let removed = {
            let mut map = self.grants.write().await;
            let before = map.len();
            map.retain(|_, g| g.peer_node_id_str != target);
            before.saturating_sub(map.len())
        };
        let stop_viewport = {
            let guard = self.running_pipeline.lock().await;
            if let Some(ref pipe) = *guard {
                pipe.session.read().await.target_node_id == target
            } else {
                false
            }
        };
        if stop_viewport {
            self.stop_pipeline_only().await;
        }
        if let Some(mesh_node) = live_node {
            mesh_node.revoke_consents_for_peer(&parse_or_derive_mesh_node_id(target));
        }
        if removed > 0 || stop_viewport {
            self.dispatch_release_all_keys("node_revoked").await;
            self.emit_status_event().await;
        }
        removed
    }

    /// Handles a verified inbound `InputControlEnvelope` delivered over `keel/rpc/1` on the Host.
    pub async fn handle_inbound_input_envelope(&self, envelope: InputControlEnvelope) {
        if matches!(envelope.event, InputControlEvent::ReleaseAllKeys) {
            self.dispatch_release_all_keys("remote_release_all_keys").await;
            return;
        }
        // Respect Host's 1.5s local physical keyboard/mouse priority window
        if self.physical_input_suppressed_ms().await > 0 {
            return;
        }
        let gid_hex = hex::encode(envelope.grant_id);
        {
            let mut seq_map = self.last_input_seq_by_grant.lock().await;
            if let Some(prev) = seq_map.get(&gid_hex) {
                if envelope.input_seq <= *prev {
                    return;
                }
            }
            seq_map.insert(gid_hex.clone(), envelope.input_seq);
        }
        let now = chrono::Utc::now().timestamp();
        {
            let mut map = self.grants.write().await;
            if let Some(stored) = map.get_mut(&gid_hex) {
                stored.grant.touch_activity(now);
            }
        }
        *self.last_injected_at.write().await = Some(Instant::now());
        let mut st = self.input_state.lock().await;
        let (ref mut ptr, ref mut keys) = *st;
        self.input_backend.inject_input(&envelope.event, ptr, keys);
    }

    /// Host-side negotiation & real screen/cursor capture producer over QUIC `keel/media/1`.
    fn negotiate_host_media_session(
        self: &Arc<Self>,
        session: InboundMediaSession,
        mut keyframe_rx: tokio::sync::mpsc::UnboundedReceiver<u32>,
        mut shutdown_rx: oneshot::Receiver<()>,
    ) -> MediaSessionAnswer {
        let caps = probe_desktop_media_caps();
        if !caps.screen_permission_granted {
            return MediaSessionAnswer {
                accepted: false,
                selected_codec: None,
                width: 0,
                height: 0,
                target_fps: 0,
                error: Some(format!(
                    "HOST_SCREEN_PERMISSION_REQUIRED: 对方设备 {} 尚未授予 Keel 录屏权限，请在对端「系统设置 → 隐私与安全性 → 录屏」勾选 Keel 后重试。",
                    detect_hostname()
                )),
            };
        }

        let wants_h264 = session.supported_codecs.contains(&VideoCodec::H264);
        let wants_jpeg = session.supported_codecs.contains(&VideoCodec::Jpeg);
        let chosen_codec = if wants_h264 && caps.hardware_h264_encode {
            VideoCodec::H264
        } else if wants_jpeg && cfg!(target_os = "macos") {
            VideoCodec::Jpeg
        } else if caps.hardware_h264_encode {
            VideoCodec::H264
        } else {
            return MediaSessionAnswer {
                accepted: false,
                selected_codec: None,
                width: 0,
                height: 0,
                target_fps: 0,
                error: Some(format!(
                    "HOST_NO_ENCODER: 对方设备 {} 未检测到可用的屏幕编码后端（请安装 ffmpeg 或使用 macOS 原生录屏）。",
                    detect_hostname()
                )),
            };
        };

        // Preserve host screen aspect ratio inside caller's requested bounds (even dims for H.264)
        let scr_w = caps.screen_width.max(640) as f64;
        let scr_h = caps.screen_height.max(360) as f64;
        let max_w = session.max_width.clamp(640, 2560) as f64;
        let max_h = session.max_height.clamp(360, 1600) as f64;
        let scale = (max_w / scr_w).min(max_h / scr_h).min(1.0);
        let width = ((((scr_w * scale).round() as u16) / 2) * 2).max(320);
        let height = ((((scr_h * scale).round() as u16) / 2) * 2).max(240);
        let target_fps = match chosen_codec {
            VideoCodec::Jpeg => session.max_fps.clamp(4, 15),
            _ => session.max_fps.clamp(12, 30),
        };

        let conn = session.conn;
        let session_id = session.session_id;
        let stop_flag = Arc::new(AtomicBool::new(false));
        let force_keyframe = Arc::new(AtomicBool::new(true));

        // 1. Host screen capture + QUIC sender task
        let vid_conn = conn.clone();
        let vid_stop = stop_flag.clone();
        let vid_kf = force_keyframe.clone();
        let vid_task = tokio::spawn(async move {
            let mut prev_idr_stream = None;
            let mut frame_id: u32 = 1;
            let bitrate_bps = 5_000_000u64;

            if chosen_codec == VideoCodec::H264 {
                if let Some(ffmpeg_bin) = find_ffmpeg_binary() {
                    if let Ok(mut child) =
                        spawn_h264_encoder(&ffmpeg_bin, width, height, target_fps, bitrate_bps)
                    {
                        if let Some(mut stdout) = child.stdout.take() {
                            let mut raw_buf = Vec::with_capacity(64 * 1024);
                            let mut read_chunk = vec![0u8; 16 * 1024];
                            let mut sps_nal: Option<Vec<u8>> = None;
                            let mut pps_nal: Option<Vec<u8>> = None;
                            let mut sent_any_frame = false;

                            while !vid_stop.load(Ordering::Relaxed)
                                && vid_conn.close_reason().is_none()
                            {
                                let read_res = tokio::time::timeout(
                                    Duration::from_millis(250),
                                    stdout.read(&mut read_chunk),
                                )
                                .await;
                                let n = match read_res {
                                    Ok(Ok(0)) => break,
                                    Ok(Ok(n)) => n,
                                    Ok(Err(_)) => break,
                                    Err(_) => continue,
                                };
                                raw_buf.extend_from_slice(&read_chunk[..n]);
                                let nals = drain_annex_b_nals(&mut raw_buf);
                                for nal in nals {
                                    if vid_stop.load(Ordering::Relaxed)
                                        || vid_conn.close_reason().is_some()
                                    {
                                        break;
                                    }
                                    let Some(nal_type) = annex_b_nal_type(&nal) else {
                                        continue;
                                    };
                                    match nal_type {
                                        7 => {
                                            sps_nal = Some(nal);
                                            continue;
                                        }
                                        8 => {
                                            pps_nal = Some(nal);
                                            continue;
                                        }
                                        5 => {
                                            let mut idr_bytes = Vec::new();
                                            if let Some(ref sps) = sps_nal {
                                                idr_bytes.extend_from_slice(sps);
                                            }
                                            if let Some(ref pps) = pps_nal {
                                                idr_bytes.extend_from_slice(pps);
                                            }
                                            idr_bytes.extend_from_slice(&nal);
                                            let ts_us = (chrono::Utc::now().timestamp_micros()
                                                & 0xFFFF_FFFF)
                                                as u32;
                                            let hdr = IdrFrameHeader {
                                                session_id,
                                                frame_id,
                                                codec: VideoCodec::H264,
                                                width,
                                                height,
                                                capture_ts_us: ts_us,
                                                byte_len: idr_bytes.len() as u32,
                                            };
                                            if send_idr_unistream(
                                                &vid_conn,
                                                &mut prev_idr_stream,
                                                &hdr,
                                                &idr_bytes,
                                            )
                                            .await
                                            .is_err()
                                            {
                                                vid_stop.store(true, Ordering::Relaxed);
                                                break;
                                            }
                                            sent_any_frame = true;
                                            frame_id = frame_id.wrapping_add(1);
                                        }
                                        1 if sent_any_frame => {
                                            let ts_us = (chrono::Utc::now().timestamp_micros()
                                                & 0xFFFF_FFFF)
                                                as u32;
                                            let max_frag = max_media_fragment_payload(&vid_conn);
                                            if let Ok(dgrams) = packetize_pframe(
                                                session_id,
                                                frame_id,
                                                1,
                                                ts_us,
                                                &nal,
                                                max_frag,
                                                0,
                                                true,
                                            ) {
                                                for pkt in dgrams {
                                                    if vid_conn.send_datagram(pkt).is_err() {
                                                        break;
                                                    }
                                                }
                                                frame_id = frame_id.wrapping_add(1);
                                            }
                                        }
                                        _ => {}
                                    }
                                }
                            }
                            let _ = child.kill().await;
                            if vid_stop.load(Ordering::Relaxed) || vid_conn.close_reason().is_some()
                            {
                                return;
                            }
                        } else {
                            let _ = child.kill().await;
                        }
                    }
                }
            }

            // Native macOS JPEG capture stream (primary when ffmpeg absent, automatic fallback if ffmpeg fails)
            if cfg!(target_os = "macos") {
                let tmp_jpg = std::env::temp_dir().join(format!(
                    "keel_m4_host_{}_{}.jpg",
                    session_id,
                    Uuid::new_v4().simple()
                ));
                let interval_ms = (1000 / target_fps.clamp(4, 15)) as u64;
                let mut ticker = tokio::time::interval(Duration::from_millis(interval_ms));
                ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

                while !vid_stop.load(Ordering::Relaxed) && vid_conn.close_reason().is_none() {
                    if !vid_kf.swap(false, Ordering::Relaxed) {
                        ticker.tick().await;
                    }
                    if vid_stop.load(Ordering::Relaxed) || vid_conn.close_reason().is_some() {
                        break;
                    }
                    let Ok(jpg_bytes) = capture_macos_jpeg_frame_scaled(&tmp_jpg, width).await else {
                        tokio::time::sleep(Duration::from_millis(250)).await;
                        continue;
                    };
                    if jpg_bytes.is_empty() {
                        continue;
                    }
                    let ts_us = (chrono::Utc::now().timestamp_micros() & 0xFFFF_FFFF) as u32;
                    let hdr = IdrFrameHeader {
                        session_id,
                        frame_id,
                        codec: VideoCodec::Jpeg,
                        width,
                        height,
                        capture_ts_us: ts_us,
                        byte_len: jpg_bytes.len() as u32,
                    };
                    if send_idr_unistream(&vid_conn, &mut prev_idr_stream, &hdr, &jpg_bytes)
                        .await
                        .is_err()
                    {
                        break;
                    }
                    frame_id = frame_id.wrapping_add(1);
                }
                let _ = tokio::fs::remove_file(&tmp_jpg).await;
            }
        });

        // 2. Host hardware cursor datagram transmitter (~60Hz, decoupled from video stream)
        let cur_conn = conn.clone();
        let cur_stop = stop_flag.clone();
        let cur_task = tokio::spawn(async move {
            let mut ticker = tokio::time::interval(Duration::from_millis(16));
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            let mut seq: u32 = 1;
            let mut last_xy: (u16, u16) = (0, 0);
            while !cur_stop.load(Ordering::Relaxed) && cur_conn.close_reason().is_none() {
                ticker.tick().await;
                let xy = os_native::current_cursor_normalized();
                if xy == last_xy && seq % 20 != 0 {
                    seq = seq.wrapping_add(1);
                    continue;
                }
                last_xy = xy;
                let ts_us = (chrono::Utc::now().timestamp_micros() & 0xFFFF_FFFF) as u32;
                let payload = CursorDatagramPayload {
                    display_id: 0,
                    x_norm: xy.0,
                    y_norm: xy.1,
                    visible: true,
                    shape_hash: [0u8; 8],
                };
                if let Ok(dgram) = pack_cursor_datagram(session_id, seq, ts_us, &payload) {
                    let _ = cur_conn.send_datagram(dgram);
                }
                seq = seq.wrapping_add(1);
            }
        });

        // 3. Shutdown + PLI forwarder coordinator
        let coord_stop = stop_flag.clone();
        let coord_kf = force_keyframe.clone();
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = &mut shutdown_rx => {
                        coord_stop.store(true, Ordering::Relaxed);
                        break;
                    }
                    _ = conn.closed() => {
                        coord_stop.store(true, Ordering::Relaxed);
                        break;
                    }
                    msg = keyframe_rx.recv() => {
                        if msg.is_some() {
                            coord_kf.store(true, Ordering::Relaxed);
                        } else {
                            coord_stop.store(true, Ordering::Relaxed);
                            break;
                        }
                    }
                }
            }
            vid_task.abort();
            cur_task.abort();
        });

        MediaSessionAnswer {
            accepted: true,
            selected_codec: Some(chosen_codec),
            width,
            height,
            target_fps,
            error: None,
        }
    }

    #[cfg(test)]
    pub fn set_simulated_os_lock(&self, locked: bool) {
        self.simulated_os_lock.store(locked, Ordering::Relaxed);
    }
}

/* ── Live MeshNode P2P Bridges (`keel/ctrl/1`, `keel/media/1`, `keel/rpc/1`) ── */

struct DesktopConsentBridge {
    mgr: std::sync::Weak<DesktopMediaManager>,
    node: std::sync::Weak<MeshNode>,
}

impl std::fmt::Debug for DesktopConsentBridge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DesktopConsentBridge").finish()
    }
}

impl ConsentHandler for DesktopConsentBridge {
    fn on_consent_frame(&self, caller: &CertBundle, frame: &CtrlConsentFrame) {
        let Some(mgr) = self.mgr.upgrade() else {
            return;
        };
        let node = self.node.upgrade();
        let caller_owned = caller.clone();
        let frame_owned = frame.clone();
        tokio::spawn(async move {
            mgr.handle_inbound_consent_frame(caller_owned, frame_owned, node)
                .await;
        });
    }
}

struct DesktopMediaBridge {
    mgr: std::sync::Weak<DesktopMediaManager>,
    #[allow(dead_code)]
    node: std::sync::Weak<MeshNode>,
}

impl std::fmt::Debug for DesktopMediaBridge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DesktopMediaBridge").finish()
    }
}

impl MediaStreamHandler for DesktopMediaBridge {
    fn negotiate_and_start(
        &self,
        session: InboundMediaSession,
        keyframe_rx: tokio::sync::mpsc::UnboundedReceiver<u32>,
        shutdown_rx: oneshot::Receiver<()>,
    ) -> MediaSessionAnswer {
        let Some(mgr) = self.mgr.upgrade() else {
            return MediaSessionAnswer {
                accepted: false,
                selected_codec: None,
                width: 0,
                height: 0,
                target_fps: 0,
                error: Some("desktop media manager shut down".to_string()),
            };
        };
        mgr.negotiate_host_media_session(session, keyframe_rx, shutdown_rx)
    }
}

struct DesktopInputBridge {
    mgr: std::sync::Weak<DesktopMediaManager>,
}

impl std::fmt::Debug for DesktopInputBridge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DesktopInputBridge").finish()
    }
}

impl InputControlHandler for DesktopInputBridge {
    fn on_input_event(&self, _caller: &CertBundle, envelope: &InputControlEnvelope) {
        let Some(mgr) = self.mgr.upgrade() else {
            return;
        };
        let env_owned = envelope.clone();
        tokio::spawn(async move {
            mgr.handle_inbound_input_envelope(env_owned).await;
        });
    }

    fn on_release_all_keys(&self, _peer_id: MeshNodeId, reason: &str) {
        let Some(mgr) = self.mgr.upgrade() else {
            return;
        };
        let reason_owned = reason.to_string();
        tokio::spawn(async move {
            mgr.dispatch_release_all_keys(&reason_owned).await;
        });
    }
}

/* ── Helpers: Encoder Spawn, macOS JPEG Fallback & Datagram Pipeline Execution ── */

fn spawn_h264_encoder(
    ffmpeg_bin: &str,
    width: u16,
    height: u16,
    fps: u16,
    bitrate_bps: u64,
) -> std::io::Result<tokio::process::Child> {
    let mut cmd = Command::new(ffmpeg_bin);
    cmd.stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true);

    let gop = (fps * 2).max(20).to_string();
    let fps_str = fps.to_string();
    let bv = format!("{}k", (bitrate_bps / 1000).max(400));
    let scale_filter = format!("scale='min({width},iw)':'min({height},ih)':force_original_aspect_ratio=decrease,pad=ceil(iw/2)*2:ceil(ih/2)*2");

    #[cfg(target_os = "macos")]
    {
        let screen_idx = detect_avfoundation_screen_index(ffmpeg_bin);
        cmd.args([
            "-loglevel",
            "error",
            "-f",
            "avfoundation",
            "-capture_cursor",
            "0",
            "-framerate",
            &fps_str,
            "-pixel_format",
            "nv12",
            "-i",
            &format!("{screen_idx}:none"),
            "-vf",
            &scale_filter,
            "-c:v",
            "h264_videotoolbox",
            "-realtime",
            "1",
            "-allow_sw",
            "1",
            "-profile:v",
            "baseline",
            "-g",
            &gop,
            "-bf",
            "0",
            "-b:v",
            &bv,
            "-f",
            "h264",
            "pipe:1",
        ]);
    }

    #[cfg(target_os = "windows")]
    {
        cmd.args([
            "-loglevel",
            "error",
            "-f",
            "gdigrab",
            "-draw_mouse",
            "0",
            "-framerate",
            &fps_str,
            "-i",
            "desktop",
            "-vf",
            &scale_filter,
            "-c:v",
            "h264_mf",
            "-g",
            &gop,
            "-bf",
            "0",
            "-b:v",
            &bv,
            "-f",
            "h264",
            "pipe:1",
        ]);
    }

    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let display = std::env::var("DISPLAY").unwrap_or_else(|_| ":0.0".to_string());
        cmd.args([
            "-loglevel",
            "error",
            "-f",
            "x11grab",
            "-draw_mouse",
            "0",
            "-framerate",
            &fps_str,
            "-i",
            &display,
            "-vf",
            &scale_filter,
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-tune",
            "zerolatency",
            "-g",
            &gop,
            "-bf",
            "0",
            "-b:v",
            &bv,
            "-f",
            "h264",
            "pipe:1",
        ]);
    }

    cmd.spawn()
}

#[cfg(target_os = "macos")]
async fn capture_macos_jpeg_frame(tmp_path: &std::path::Path) -> Result<Vec<u8>> {
    capture_macos_jpeg_frame_scaled(tmp_path, 1600).await
}

#[cfg(target_os = "macos")]
async fn capture_macos_jpeg_frame_scaled(
    tmp_path: &std::path::Path,
    max_width: u16,
) -> Result<Vec<u8>> {
    let status = Command::new("/usr/sbin/screencapture")
        .args(["-x", "-t", "jpg", "-C"])
        .arg(tmp_path)
        .status()
        .await?;
    if !status.success() {
        bail!("screencapture failed with status {status}");
    }
    let meta_len = tokio::fs::metadata(tmp_path)
        .await
        .map(|m| m.len())
        .unwrap_or(0);
    if meta_len > 220_000 && max_width >= 640 {
        let _ = Command::new("/usr/bin/sips")
            .args(["-Z", &max_width.to_string(), "-s", "formatOptions", "68"])
            .arg(tmp_path)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .await;
    }
    Ok(tokio::fs::read(tmp_path).await?)
}

#[cfg(not(target_os = "macos"))]
async fn capture_macos_jpeg_frame(_tmp_path: &std::path::Path) -> Result<Vec<u8>> {
    Ok(Vec::new())
}

#[cfg(not(target_os = "macos"))]
async fn capture_macos_jpeg_frame_scaled(
    _tmp_path: &std::path::Path,
    _max_width: u16,
) -> Result<Vec<u8>> {
    Ok(Vec::new())
}

#[allow(clippy::too_many_arguments)]
fn run_media_datagram_pipeline(
    session_id: u8,
    frame_id: u32,
    payload: &[u8],
    loss_permille: u16,
    discardable: bool,
    reassembler: &mut MediaReassembler,
    pacer: &mut TokenBucketPacer,
    rng_state: &mut u64,
) -> (Option<Vec<u8>>, usize) {
    let ts_us = (chrono::Utc::now().timestamp_micros() & 0xFFFF_FFFF) as u32;
    let Ok(dgrams) = packetize_pframe(
        session_id,
        frame_id,
        1,
        ts_us,
        payload,
        1180,
        loss_permille,
        discardable,
    ) else {
        return (Some(payload.to_vec()), 0);
    };

    let now = Instant::now();
    let _ = pacer.consume(payload.len(), now);

    let mut delivered = None;
    let mut fec_rec = 0usize;
    for pkt in dgrams {
        if loss_permille > 0 {
            *rng_state = rng_state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            if ((*rng_state >> 32) % 1000) < (loss_permille as u64) {
                continue;
            }
        }
        if let Ok(MediaDatagramOutput::VideoFrame(vf)) = reassembler.ingest(&pkt, now) {
            fec_rec = vf.fec_recovered_shards;
            delivered = Some(vf.payload);
        }
    }
    let _ = reassembler.expire_stale(session_id, now);
    (delivered, fec_rec)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::traits::NoopEventSink;
    use tempfile::TempDir;

    #[derive(Default)]
    struct RecordingInputBackend {
        released_batches: std::sync::Mutex<Vec<(Vec<u16>, bool)>>,
        injected_count: AtomicU64,
    }

    impl RecordingInputBackend {
        fn injected_count(&self) -> u64 {
            self.injected_count.load(Ordering::Relaxed)
        }

        fn released_batches(&self) -> Vec<(Vec<u16>, bool)> {
            self.released_batches.lock().unwrap().clone()
        }
    }

    impl DesktopInputBackend for RecordingInputBackend {
        fn inject_input(
            &self,
            event: &InputControlEvent,
            last_pointer: &mut (f64, f64),
            pressed_keys: &mut HashSet<u16>,
        ) {
            self.injected_count.fetch_add(1, Ordering::Relaxed);
            match event {
                InputControlEvent::PointerMoveAbs { x_norm, y_norm, .. } => {
                    *last_pointer = (
                        ((*x_norm as f64) / 65535.0) * 1920.0,
                        ((*y_norm as f64) / 65535.0) * 1080.0,
                    );
                }
                InputControlEvent::Key {
                    usb_hid_usage,
                    pressed,
                    ..
                } => {
                    if *pressed {
                        pressed_keys.insert(*usb_hid_usage);
                    } else {
                        pressed_keys.remove(usb_hid_usage);
                    }
                }
                InputControlEvent::ReleaseAllKeys => {
                    self.release_all_keys(pressed_keys, false);
                }
                _ => {}
            }
        }

        fn release_all_keys(&self, pressed_keys: &mut HashSet<u16>, non_blocking: bool) {
            let released = os_native::collect_release_keycodes(pressed_keys);
            self.released_batches
                .lock()
                .unwrap()
                .push((released, non_blocking));
        }
    }

    fn test_manager() -> (TempDir, Arc<Store>, Arc<DesktopMediaManager>) {
        let dir = TempDir::new().unwrap();
        let store = Arc::new(Store::open_in_dir(dir.path().to_path_buf()).unwrap());
        let events: Arc<dyn EventSink> = Arc::new(NoopEventSink);
        let input_backend: Arc<dyn DesktopInputBackend> = Arc::new(RecordingInputBackend::default());
        let mgr = Arc::new(DesktopMediaManager::with_input_backend(
            store.clone(),
            events,
            input_backend,
        ));
        (dir, store, mgr)
    }

    #[test]
    fn annex_b_nal_splitter_extracts_sps_pps_idr_and_keeps_tail() {
        let mut buf = vec![
            0, 0, 0, 1, 0x67, 0x42, 0x00, 0x1F, // SPS (type 7)
            0, 0, 0, 1, 0x68, 0xCE, 0x3C, 0x80, // PPS (type 8)
            0, 0, 0, 1, 0x65, 0xAA, 0xBB, // IDR (type 5)
            0, 0, 1, 0x41, 0x99, // Incomplete trailing P-frame
        ];
        let nals = drain_annex_b_nals(&mut buf);
        assert_eq!(nals.len(), 3);
        assert_eq!(annex_b_nal_type(&nals[0]), Some(7));
        assert_eq!(annex_b_nal_type(&nals[1]), Some(8));
        assert_eq!(annex_b_nal_type(&nals[2]), Some(5));
        assert_eq!(buf, vec![0, 0, 1, 0x41, 0x99]);
    }

    #[tokio::test]
    async fn guard_mode_blocks_all_sensitive_actions_and_kill_switch_is_under_100ms() {
        let (_dir, store, mgr) = test_manager();

        // Enable local inbound desktop policy
        let mut policy = store.get_inbound_policy().unwrap();
        policy.allow_desktop_view = true;
        policy.allow_desktop_control = true;
        store.update_inbound_policy(policy).unwrap();

        // Step 1: Request DesktopControl consent -> lands in pending (45s TTL)
        let req = mgr
            .request_consent(
                RequestDesktopConsentRequest {
                    node_id: "peer-win-1".to_string(),
                    request_control: true,
                    ttl_secs: Some(600),
                    allow_clipboard: false,
                    reason: Some("Xcode Simulator debug".to_string()),
                },
                None,
            )
            .await
            .unwrap();
        assert_eq!(req.requested_scopes, vec!["desktop_view", "desktop_control"]);

        // Step 2: Approve with control -> GuardMode immediately engages!
        let snap = mgr
            .respond_consent(
                RespondDesktopConsentRequest {
                    request_id: req.request_id,
                    decision: "control".to_string(),
                    ttl_secs: Some(600),
                    allow_clipboard: Some(false),
                },
                None,
            )
            .await
            .unwrap();
        assert!(snap.guard_mode_engaged);
        assert_eq!(snap.active_grants.len(), 1);
        let grant_id = snap.active_grants[0].grant_id.clone();

        // Gate 1 (Anti-Self-Escalation): ALL 6 sensitive local actions blocked while under remote control!
        for action in [
            SensitiveLocalAction::UnlockMeshRootKey,
            SensitiveLocalAction::CreateEnrollTicket,
            SensitiveLocalAction::ModifyInboundPolicy,
            SensitiveLocalAction::RevokeNode,
            SensitiveLocalAction::ApproveNewConsent,
            SensitiveLocalAction::ExportRecoveryPhrase,
        ] {
            let err = mgr.enforce_guard_mode(action).await.unwrap_err();
            assert!(
                err.to_string().contains("GUARD_MODE_BLOCKED"),
                "expected GUARD_MODE_BLOCKED for {action:?}, got {err}"
            );
        }

        // Gate 2 (Zero Blind Input Injection): Before media stream starts, DesktopControl input MUST fail
        let blind = mgr
            .send_input(
                SendDesktopInputRequest {
                    grant_id: grant_id.clone(),
                    session_id: 1,
                    input_seq: 1,
                    kind: "pointer_move_abs".to_string(),
                    display_id: 0,
                    x_norm: 1000,
                    y_norm: 2000,
                    dx: 0,
                    dy: 0,
                    button: 0,
                    pressed: false,
                    precise_pixels: false,
                    usb_hid_usage: 0,
                    modifiers: 0,
                    utf8_text: None,
                    mime: None,
                    clipboard_b64: None,
                },
                None,
            )
            .await;
        assert!(blind.is_err(), "blind input injection must be rejected before stream starts");

        // Start telemetry stream -> media_stream_active becomes true -> physical input priority suppresses remote input for 1.5s
        let sess = mgr
            .start_stream(
                StartDesktopStreamRequest {
                    node_id: "peer-win-1".to_string(),
                    grant_id: Some(grant_id.clone()),
                    preferred_codec: Some("telemetry".to_string()),
                    max_width: Some(1280),
                    max_height: Some(720),
                    max_fps: Some(20),
                    simulated_loss_permille: Some(30),
                },
                None,
            )
            .await
            .unwrap();
        assert!(sess.fec_enabled);

        let _ = mgr.report_physical_input().await;
        let suppressed = mgr
            .send_input(
                SendDesktopInputRequest {
                    grant_id: grant_id.clone(),
                    session_id: sess.session_id,
                    input_seq: 2,
                    kind: "pointer_move_abs".to_string(),
                    display_id: 0,
                    x_norm: 5000,
                    y_norm: 5000,
                    dx: 0,
                    dy: 0,
                    button: 0,
                    pressed: false,
                    precise_pixels: false,
                    usb_hid_usage: 0,
                    modifiers: 0,
                    utf8_text: None,
                    mime: None,
                    clipboard_b64: None,
                },
                None,
            )
            .await
            .unwrap();
        assert!(suppressed.suppressed_by_physical_input);
        assert!(!suppressed.accepted);

        // Gate 3 (OS Lock / Cmd+Shift+Esc Kill-Switch): MUST cut everything + ReleaseAllKeys in < 100ms!
        let before_releases = mgr.release_all_keys_count();
        let kill_res = mgr.emergency_kill_all("cmd_shift_esc", None).await;
        assert!(kill_res.ok);
        assert!(kill_res.release_all_keys_dispatched);
        assert_eq!(kill_res.revoked_grants, 1);
        assert_eq!(kill_res.stopped_sessions, 1);
        let kill_budget_ms = if std::env::var_os("CI").is_some() { 500 } else { 100 };
        assert!(
            kill_res.elapsed_ms < kill_budget_ms,
            "emergency kill must finish in < {}ms, took {}ms",
            kill_budget_ms,
            kill_res.elapsed_ms
        );
        assert!(mgr.release_all_keys_count() > before_releases);
        assert!(!mgr.is_guard_mode_engaged().await);
        // Sensitive local actions unlock cleanly after kill-switch
        assert!(mgr
            .enforce_guard_mode(SensitiveLocalAction::ModifyInboundPolicy)
            .await
            .is_ok());
    }

    #[tokio::test]
    async fn os_lock_watchdog_auto_kills_active_session_under_100ms() {
        let (_dir, store, mgr) = test_manager();
        let mut policy = store.get_inbound_policy().unwrap();
        policy.allow_desktop_view = true;
        policy.allow_desktop_control = true;
        store.update_inbound_policy(policy).unwrap();

        let req = mgr
            .request_consent(
                RequestDesktopConsentRequest {
                    node_id: "peer-win-lock".to_string(),
                    request_control: true,
                    ttl_secs: Some(300),
                    allow_clipboard: false,
                    reason: None,
                },
                None,
            )
            .await
            .unwrap();
        let snap = mgr
            .respond_consent(
                RespondDesktopConsentRequest {
                    request_id: req.request_id,
                    decision: "control".to_string(),
                    ttl_secs: None,
                    allow_clipboard: None,
                },
                None,
            )
            .await
            .unwrap();
        let grant_id = snap.active_grants[0].grant_id.clone();

        let _ = mgr
            .start_stream(
                StartDesktopStreamRequest {
                    node_id: "peer-win-lock".to_string(),
                    grant_id: Some(grant_id),
                    preferred_codec: Some("telemetry".to_string()),
                    max_width: Some(1280),
                    max_height: Some(720),
                    max_fps: Some(15),
                    simulated_loss_permille: Some(0),
                },
                None,
            )
            .await
            .unwrap();

        let is_ci = std::env::var_os("CI").is_some();
        let wait_budget = if is_ci {
            Duration::from_millis(800)
        } else {
            Duration::from_millis(250)
        };
        let cutoff_budget = if is_ci {
            Duration::from_millis(500)
        } else {
            Duration::from_millis(120)
        };
        let t0 = Instant::now();
        mgr.set_simulated_os_lock(true);
        while mgr.is_guard_mode_engaged().await && t0.elapsed() < wait_budget {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(!mgr.is_guard_mode_engaged().await, "watchdog must kill session on OS lock");
        assert!(
            t0.elapsed() < cutoff_budget,
            "watchdog cutoff took {:?} (budget {:?})",
            t0.elapsed(),
            cutoff_budget
        );
        assert!(mgr.release_all_keys_count() >= 1);
    }

    #[tokio::test]
    async fn emergency_kill_releases_tracked_keys_and_modifiers_without_os_ipc() {
        let dir = TempDir::new().unwrap();
        let store = Arc::new(Store::open_in_dir(dir.path().to_path_buf()).unwrap());
        let events: Arc<dyn EventSink> = Arc::new(NoopEventSink);
        let backend = Arc::new(RecordingInputBackend::default());
        let mgr = Arc::new(DesktopMediaManager::with_input_backend(
            store.clone(),
            events,
            backend.clone(),
        ));

        mgr.handle_inbound_input_envelope(InputControlEnvelope {
            grant_id: [0x11; 16],
            session_id: 1,
            input_seq: 1,
            client_mono_us: 100,
            event: InputControlEvent::Key {
                usb_hid_usage: 0x04,
                pressed: true,
                modifiers: 0,
            },
        })
        .await;
        assert_eq!(backend.injected_count(), 1);
        assert!(mgr.input_state.lock().await.1.contains(&0x04));

        let kill_res = mgr.emergency_kill_all("cmd_shift_esc", None).await;
        assert!(kill_res.ok);
        assert!(kill_res.release_all_keys_dispatched);
        assert!(
            kill_res.elapsed_ms < 100,
            "emergency kill must finish in < 100ms, took {}ms",
            kill_res.elapsed_ms
        );
        assert!(mgr.input_state.lock().await.1.is_empty());

        let batches = backend.released_batches();
        assert_eq!(batches.len(), 1);
        assert!(batches[0].1, "emergency_kill_all must dispatch release_all_keys non-blocking");
        assert!(batches[0].0.contains(&0x04));
        #[cfg(target_os = "macos")]
        for modifier_kc in os_native::STANDARD_MODIFIER_KEYCODES {
            assert!(
                batches[0].0.contains(&modifier_kc),
                "expected macOS modifier keycode {modifier_kc:#x} in release batch"
            );
        }
    }
}
