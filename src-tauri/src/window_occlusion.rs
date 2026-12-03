//! Detects when the player window is completely covered by other windows.
//!
//! Occlusion is checked with a bounded poll instead of a per-frame callback. A
//! positive result requires opaque, visible, non-cloaked windows above the
//! player to cover its entire extended frame. Any uncertain window state is
//! treated as visible so rendering is never disabled speculatively.

use std::sync::atomic::{AtomicBool, Ordering};

pub static WINDOW_OCCLUDED: AtomicBool = AtomicBool::new(false);

const MAX_UNCOVERED_RECTS: usize = 4096;

#[cfg(windows)]
const MAX_WINDOWS: usize = 256;

#[cfg(windows)]
const POLL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(750);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Rect {
    pub const fn new(left: i32, top: i32, right: i32, bottom: i32) -> Self {
        Self {
            left,
            top,
            right,
            bottom,
        }
    }

    pub const fn is_empty(self) -> bool {
        self.left >= self.right || self.top >= self.bottom
    }

    #[cfg(windows)]
    fn intersects(self, other: Rect) -> bool {
        self.left < other.right
            && other.left < self.right
            && self.top < other.bottom
            && other.top < self.bottom
    }
}

/// Returns whether the opaque `occluders` fully cover `target`.
pub fn is_fully_covered(target: Rect, occluders: &[Rect]) -> bool {
    if target.is_empty() {
        return false;
    }
    let mut remaining = vec![target];
    for occluder in occluders {
        subtract_rect(&mut remaining, *occluder);
        if remaining.is_empty() {
            return true;
        }
        if remaining.len() > MAX_UNCOVERED_RECTS {
            return false;
        }
    }
    false
}

fn subtract_rect(remaining: &mut Vec<Rect>, cut: Rect) {
    if cut.is_empty() {
        return;
    }
    let mut next = Vec::with_capacity(remaining.len().saturating_mul(2));
    for rect in remaining.drain(..) {
        let left = rect.left.max(cut.left);
        let top = rect.top.max(cut.top);
        let right = rect.right.min(cut.right);
        let bottom = rect.bottom.min(cut.bottom);
        if left >= right || top >= bottom {
            next.push(rect);
            continue;
        }
        if top > rect.top {
            next.push(Rect::new(rect.left, rect.top, rect.right, top));
        }
        if bottom < rect.bottom {
            next.push(Rect::new(rect.left, bottom, rect.right, rect.bottom));
        }
        if left > rect.left {
            next.push(Rect::new(rect.left, top, left, bottom));
        }
        if right < rect.right {
            next.push(Rect::new(right, top, rect.right, bottom));
        }
    }
    *remaining = next;
}

pub fn is_occluded() -> bool {
    WINDOW_OCCLUDED.load(Ordering::Relaxed)
}

#[cfg(windows)]
pub fn start_monitor(app: tauri::AppHandle, target: isize) {
    let spawn = std::thread::Builder::new()
        .name("window-occlusion".into())
        .spawn(move || {
            tracing::info!(
                target: "window",
                event = "occlusion_monitor_started",
                "window occlusion monitor started"
            );
            loop {
                if unsafe { win::IsWindow(target) } == 0 {
                    break;
                }
                publish(&app, detect_occlusion(target));
                std::thread::sleep(POLL_INTERVAL);
            }
        });
    if let Err(error) = spawn {
        tracing::warn!(%error, "failed to start window occlusion monitor");
    }
}

#[cfg(windows)]
fn publish(app: &tauri::AppHandle, state: Option<bool>) {
    use tauri::Emitter;

    // Unknown state means visible: never stop rendering on a failed query.
    let occluded = state.unwrap_or(false);
    let previous = WINDOW_OCCLUDED.swap(occluded, Ordering::Relaxed);
    if previous == occluded {
        return;
    }
    tracing::info!(
        target: "window",
        event = "window_visibility_changed",
        occluded,
        known = state.is_some(),
        "window visibility changed"
    );
    let _ = app.emit("window:occluded", occluded);
}

#[cfg(windows)]
fn detect_occlusion(target: isize) -> Option<bool> {
    if target == 0 {
        return None;
    }
    // Minimization has its own event path in lib.rs.
    if unsafe { win::IsIconic(target) } != 0 {
        return Some(false);
    }
    if unsafe { win::IsWindowVisible(target) } == 0 {
        return Some(false);
    }
    if let Some(true) = window_is_cloaked(target) {
        return Some(true);
    }
    let target_rect = window_bounds(target)?;

    let mut occluders = Vec::new();
    let mut current = unsafe { win::GetWindow(target, win::GW_HWNDPREV) };
    let mut inspected = 0usize;
    while current != 0 {
        inspected += 1;
        if inspected > MAX_WINDOWS {
            return None;
        }
        let next = unsafe { win::GetWindow(current, win::GW_HWNDPREV) };
        if current != target
            && unsafe { win::IsWindowVisible(current) } != 0
            && unsafe { win::IsIconic(current) } == 0
        {
            let rect = window_bounds(current)?;
            if rect.intersects(target_rect) {
                match window_is_cloaked(current) {
                    Some(true) => {}
                    Some(false) => match window_is_opaque(current) {
                        Some(true) => occluders.push(rect),
                        Some(false) => {}
                        None => return None,
                    },
                    None => return None,
                }
            }
        }
        current = next;
    }
    Some(is_fully_covered(target_rect, &occluders))
}

#[cfg(windows)]
fn window_bounds(hwnd: isize) -> Option<Rect> {
    use std::ffi::c_void;
    use std::mem::size_of;

    let mut rect = win::WinRect::default();
    let result = unsafe {
        win::DwmGetWindowAttribute(
            hwnd,
            win::DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut rect as *mut _ as *mut c_void,
            size_of::<win::WinRect>() as u32,
        )
    };
    if result == 0 {
        let bounds = Rect::new(rect.left, rect.top, rect.right, rect.bottom);
        if !bounds.is_empty() {
            return Some(bounds);
        }
    }
    let mut fallback = win::WinRect::default();
    if unsafe { win::GetWindowRect(hwnd, &mut fallback) } != 0 {
        let bounds = Rect::new(fallback.left, fallback.top, fallback.right, fallback.bottom);
        if !bounds.is_empty() {
            return Some(bounds);
        }
    }
    None
}

#[cfg(windows)]
fn window_is_cloaked(hwnd: isize) -> Option<bool> {
    use std::ffi::c_void;
    use std::mem::size_of;

    let mut cloaked = 0u32;
    let result = unsafe {
        win::DwmGetWindowAttribute(
            hwnd,
            win::DWMWA_CLOAKED,
            &mut cloaked as *mut _ as *mut c_void,
            size_of::<u32>() as u32,
        )
    };
    if result == 0 {
        Some(cloaked != 0)
    } else {
        None
    }
}

#[cfg(windows)]
fn window_is_opaque(hwnd: isize) -> Option<bool> {
    let style = unsafe { win::GetWindowLongW(hwnd, win::GWL_EXSTYLE) } as u32;
    if style & win::WS_EX_LAYERED == 0 {
        return Some(true);
    }
    let mut key = 0u32;
    let mut alpha = 0u8;
    let mut flags = 0u32;
    if unsafe { win::GetLayeredWindowAttributes(hwnd, &mut key, &mut alpha, &mut flags) } == 0 {
        return None;
    }
    // Per-pixel alpha has no LWA_* flag; its effective opacity is unknown.
    if flags & (win::LWA_ALPHA | win::LWA_COLORKEY) == 0 {
        return None;
    }
    if flags & win::LWA_ALPHA != 0 && alpha < 255 {
        return Some(false);
    }
    if flags & win::LWA_COLORKEY != 0 {
        return Some(false);
    }
    Some(true)
}

#[cfg(windows)]
mod win {
    use std::ffi::c_void;

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    pub struct WinRect {
        pub left: i32,
        pub top: i32,
        pub right: i32,
        pub bottom: i32,
    }

    pub const GW_HWNDPREV: u32 = 3;
    pub const GWL_EXSTYLE: i32 = -20;
    pub const WS_EX_LAYERED: u32 = 0x0008_0000;
    pub const LWA_COLORKEY: u32 = 0x0000_0001;
    pub const LWA_ALPHA: u32 = 0x0000_0002;
    pub const DWMWA_EXTENDED_FRAME_BOUNDS: u32 = 9;
    pub const DWMWA_CLOAKED: u32 = 14;

    #[link(name = "user32")]
    extern "system" {
        pub fn GetWindow(hwnd: isize, command: u32) -> isize;
        pub fn IsWindow(hwnd: isize) -> i32;
        pub fn IsWindowVisible(hwnd: isize) -> i32;
        pub fn IsIconic(hwnd: isize) -> i32;
        pub fn GetWindowRect(hwnd: isize, rect: *mut WinRect) -> i32;
        pub fn GetWindowLongW(hwnd: isize, index: i32) -> i32;
        pub fn GetLayeredWindowAttributes(
            hwnd: isize,
            key: *mut u32,
            alpha: *mut u8,
            flags: *mut u32,
        ) -> i32;
    }

    #[link(name = "dwmapi")]
    extern "system" {
        pub fn DwmGetWindowAttribute(
            hwnd: isize,
            attribute: u32,
            value: *mut c_void,
            size: u32,
        ) -> i32;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(left: i32, top: i32, right: i32, bottom: i32) -> Rect {
        Rect::new(left, top, right, bottom)
    }

    #[test]
    fn a_single_opaque_window_can_cover_the_target() {
        assert!(is_fully_covered(
            rect(0, 0, 800, 600),
            &[rect(-10, -10, 810, 610)]
        ));
    }

    #[test]
    fn partial_coverage_keeps_the_window_visible() {
        assert!(!is_fully_covered(
            rect(0, 0, 800, 600),
            &[rect(0, 0, 800, 300)]
        ));
    }

    #[test]
    fn adjacent_opaque_windows_cover_by_union() {
        assert!(is_fully_covered(
            rect(0, 0, 800, 600),
            &[rect(0, 0, 800, 300), rect(0, 300, 800, 600),]
        ));
    }

    #[test]
    fn overlapping_windows_leave_no_gap() {
        assert!(is_fully_covered(
            rect(0, 0, 800, 600),
            &[rect(0, 0, 500, 600), rect(300, 0, 800, 600),]
        ));
    }

    #[test]
    fn any_remaining_gap_means_not_fully_covered() {
        assert!(!is_fully_covered(
            rect(0, 0, 800, 600),
            &[rect(0, 0, 500, 600), rect(300, 0, 800, 300),]
        ));
    }

    #[test]
    fn zero_area_occluders_are_ignored() {
        assert!(!is_fully_covered(
            rect(0, 0, 800, 600),
            &[rect(10, 10, 10, 10)]
        ));
    }

    #[test]
    fn many_striped_windows_cover_without_gaps() {
        let occluders: Vec<Rect> = (0..100)
            .map(|index| rect(index * 8, 0, (index + 1) * 8, 600))
            .collect();
        assert!(is_fully_covered(rect(0, 0, 800, 600), &occluders));
    }
}
