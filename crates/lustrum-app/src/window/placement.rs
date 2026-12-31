//! Where Windows itself has a window.
//!
//! GPUI counts with the frame and the scale that a window was created with. So it doesn't tell where the window is after
//! that has been on a screen with another scale, and doesn't open it where it is asked to on such a screen.
#![allow(unsafe_code)]

use std::{ffi::c_void, mem, sync::OnceLock};

use gpui_kit::{App, Bounds, DevicePixels, DisplayId, Window, WindowBounds, point};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows::{
    Win32::{
        Foundation::{HWND, RECT},
        Graphics::Gdi::{GetMonitorInfoW, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow},
        System::LibraryLoader::{GetModuleHandleW, GetProcAddress},
        UI::{
            HiDpi::{GetDpiForMonitor, GetSystemMetricsForDpi, MDT_EFFECTIVE_DPI},
            WindowsAndMessaging::{
                GetWindowPlacement, GetWindowRect, IsWindowVisible, SM_CXPADDEDBORDER, SM_CXSIZEFRAME,
                SW_SHOWMAXIMIZED, SW_SHOWMINIMIZED, SW_SHOWNORMAL, SetWindowPlacement, USER_DEFAULT_SCREEN_DPI,
                WINDOWPLACEMENT,
            },
        },
    },
    core::{BOOL, s, w},
};

use super::{
    memory::Seen,
    place::{Opening, Screen, Spot},
};

/// `None` for a screen of a test.
pub fn scale_of(screen: DisplayId) -> Option<f32> {
    let monitor = HMONITOR(u64::from(screen) as *mut c_void);
    let (mut dpi, mut same) = (0, 0);
    // SAFETY: both numbers outlive the call, which refuses a monitor that isn't there.
    unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &raw mut dpi, &raw mut same) }.ok()?;
    Some(dpi as f32 / USER_DEFAULT_SCREEN_DPI as f32)
}

/// What to ask GPUI for, so that the window opens there at once, if it is created on a screen with the scale of the main
/// one.
pub fn bounds_for_gpui(opening: &Opening, cx: &App) -> WindowBounds {
    let main_scale = cx.primary_display().and_then(|main| scale_of(main.id()));
    let (Some(scale), Some(main_scale)) = (opening.scale, main_scale) else {
        return opening.bounds;
    };
    let mut content = opening.bounds.get_bounds().to_device_pixels(scale);
    // GPUI takes half of the frame below the window to be above it.
    content.origin.y += (frame(main_scale) / 2).into();
    let bounds = content.to_pixels(scale);
    match opening.bounds {
        WindowBounds::Windowed(_) => WindowBounds::Windowed(bounds),
        WindowBounds::Maximized(_) => WindowBounds::Maximized(bounds),
        WindowBounds::Fullscreen(_) => WindowBounds::Fullscreen(bounds),
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Handle(HWND);

impl Handle {
    /// `None` for a window of a test.
    pub fn of(window: &Window) -> Option<Self> {
        match HasWindowHandle::window_handle(window).ok()?.as_raw() {
            RawWindowHandle::Win32(handle) => Some(Self(HWND(handle.hwnd.get() as *mut c_void))),
            _ => None,
        }
    }

    pub fn seen(self, is_fullscreen: bool, cx: &App) -> Option<Seen> {
        let placement = self.placement()?;
        if placement.showCmd == SW_SHOWMINIMIZED.0.cast_unsigned() {
            return None;
        }
        // SAFETY: any window can be asked for, even one that has gone.
        let monitor = unsafe { MonitorFromWindow(self.0, MONITOR_DEFAULTTONEAREST) };
        let screen = Screen::of(&*cx.find_display(DisplayId::new(monitor.0 as u64))?);
        let scale = screen.scale?;
        let is_normal = placement.showCmd == SW_SHOWNORMAL.0.cast_unsigned();
        let snapped = is_normal.then(|| self.snapped(monitor)).flatten();
        let window = snapped.unwrap_or(placement.rcNormalPosition);
        let content = inside(window, scale).to_pixels(scale);
        Some(Seen {
            spot: (!is_fullscreen).then(|| Spot::new(content, Some(&screen))),
            is_maximised: placement.showCmd == SW_SHOWMAXIMIZED.0.cast_unsigned(),
        })
    }

    /// Puts the window exactly there, or the one that a maximised window becomes again. This calls back into GPUI, so
    /// nothing may be borrowed from it.
    pub fn put(self, opening: &Opening) {
        let Some(scale) = opening.scale else {
            return;
        };
        let wanted = around(opening.bounds.get_bounds().to_device_pixels(scale), scale);
        // If the window comes to a screen with another scale, GPUI resizes it, and it has to be put there again.
        for _ in 0..2 {
            // SAFETY: any window can be asked for, even one that has gone.
            let is_visible = unsafe { IsWindowVisible(self.0) }.as_bool();
            let Some(placement) = self.placement().filter(|_| is_visible) else {
                return;
            };
            if placement.rcNormalPosition == wanted {
                return;
            }
            // GPUI may still be about to maximise it, which this would otherwise undo.
            let show = match opening.bounds {
                WindowBounds::Maximized(_) => SW_SHOWMAXIMIZED.0.cast_unsigned(),
                _ => placement.showCmd,
            };
            let placement = WINDOWPLACEMENT {
                showCmd: show,
                rcNormalPosition: wanted,
                ..placement
            };
            // SAFETY: the window belongs to this thread, and `placement` outlives the call.
            if let Err(error) = unsafe { SetWindowPlacement(self.0, &raw const placement) } {
                tracing::debug!("the window can't be put where it was: {error}");
                return;
            }
        }
    }

    /// Where a window is that Windows has snapped to a part of the screen. Its placement only has the place from before.
    fn snapped(self, monitor: HMONITOR) -> Option<RECT> {
        let is_arranged = is_window_arranged()?;
        let mut window = RECT::default();
        let mut screen = MONITORINFO {
            cbSize: u32::try_from(size_of::<MONITORINFO>()).ok()?,
            ..MONITORINFO::default()
        };
        // SAFETY: both structures outlive the calls, which refuse a window or a monitor that has gone.
        unsafe {
            if !is_arranged(self.0).as_bool() {
                return None;
            }
            GetWindowRect(self.0, &raw mut window).ok()?;
            GetMonitorInfoW(monitor, &raw mut screen).ok().ok()?;
        }
        Some(as_placements_count(window, screen.rcMonitor, screen.rcWork))
    }

    fn placement(self) -> Option<WINDOWPLACEMENT> {
        let mut placement = WINDOWPLACEMENT {
            length: u32::try_from(size_of::<WINDOWPLACEMENT>()).ok()?,
            ..WINDOWPLACEMENT::default()
        };
        // SAFETY: `placement` says its own length and outlives the call, which refuses a window that has gone.
        unsafe { GetWindowPlacement(self.0, &raw mut placement) }.ok()?;
        Some(placement)
    }
}

type IsWindowArranged = unsafe extern "system" fn(HWND) -> BOOL;

/// `None` before version 1903 of Windows 10. A program that links to it wouldn't start there.
fn is_window_arranged() -> Option<IsWindowArranged> {
    static FOUND: OnceLock<Option<IsWindowArranged>> = OnceLock::new();
    *FOUND.get_or_init(|| {
        // SAFETY: this library stays loaded, and the function has this signature.
        unsafe {
            let library = GetModuleHandleW(w!("user32.dll")).ok()?;
            let function = GetProcAddress(library, s!("IsWindowArranged"))?;
            Some(mem::transmute::<unsafe extern "system" fn() -> isize, IsWindowArranged>(function))
        }
    })
}

/// A placement begins to count where the taskbar ends.
fn as_placements_count(window: RECT, screen: RECT, free: RECT) -> RECT {
    let (right, down) = (free.left - screen.left, free.top - screen.top);
    RECT {
        left: window.left - right,
        top: window.top - down,
        right: window.right - right,
        bottom: window.bottom - down,
    }
}

/// The window with its frame, which can't be seen, and isn't above the title bar.
fn around(content: Bounds<DevicePixels>, scale: f32) -> RECT {
    let frame = frame(scale);
    RECT {
        left: content.left().0 - frame,
        top: content.top().0,
        right: content.right().0 + frame,
        bottom: content.bottom().0 + frame,
    }
}

fn inside(window: RECT, scale: f32) -> Bounds<DevicePixels> {
    let frame = frame(scale);
    Bounds::from_corners(
        point((window.left + frame).into(), window.top.into()),
        point((window.right - frame).into(), (window.bottom - frame).into()),
    )
}

fn frame(scale: f32) -> i32 {
    // SAFETY: it only reads numbers of the system.
    unsafe {
        GetSystemMetricsForDpi(SM_CXSIZEFRAME, dpi(scale)) + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi(scale))
    }
}

fn dpi(scale: f32) -> u32 {
    (scale * USER_DEFAULT_SCREEN_DPI as f32).round() as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_placement_begins_to_count_beside_the_taskbar_wherever_that_is() {
        let rect = |left, top, right, bottom| RECT {
            left,
            top,
            right,
            bottom,
        };
        let screen = rect(-1920, 200, 0, 1280);
        let window = rect(-1000, 300, -200, 900);
        for (free, expected) in [
            (rect(-1920, 200, 0, 1232), window),
            (rect(-1920, 200, -48, 1280), window),
            (rect(-1920, 248, 0, 1280), rect(-1000, 252, -200, 852)),
            (rect(-1872, 200, 0, 1280), rect(-1048, 300, -248, 900)),
        ] {
            assert_eq!(as_placements_count(window, screen, free), expected);
        }
    }
}
