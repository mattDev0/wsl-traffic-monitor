//! Native Windows system tray UI implementation.
#![cfg(windows)]
#![allow(non_snake_case)]
#![allow(
    clippy::borrow_as_ptr,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    clippy::needless_pass_by_value,
    clippy::too_many_lines,
    clippy::unreadable_literal
)]

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
    Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CS_HREDRAW, CS_VREDRAW, CW_USEDEFAULT, CreatePopupMenu, CreateWindowExW,
    DefWindowProcW, DestroyIcon, DestroyMenu, DestroyWindow, DispatchMessageW, GetCursorPos,
    GetMessageW, HICON, IDI_APPLICATION, KillTimer, LoadIconW, MF_GRAYED, MF_SEPARATOR, MF_STRING,
    PostMessageW, PostQuitMessage, RegisterClassW, RegisterWindowMessageW, SM_CXSMICON,
    SM_CYSMICON, SetForegroundWindow, SetTimer, TPM_BOTTOMALIGN, TPM_LEFTALIGN, TrackPopupMenu,
    TranslateMessage, WINDOW_EX_STYLE, WM_CLOSE, WM_COMMAND, WM_DESTROY, WM_ENDSESSION,
    WM_LBUTTONUP, WM_RBUTTONUP, WM_TIMER, WM_USER, WNDCLASSW, WS_OVERLAPPEDWINDOW,
};
use windows::core::{PCWSTR, w};
use wsl_traffic_core::{SpeedUnit, format_speed, format_speed_compact_with_unit};
use wsl_traffic_monitor::{
    MonitorState, MonitorStateSnapshot, NetworkProvider, WslTrafficMonitorService,
};

use crate::{icon_math, win_history, win_overlay};

const WM_TRAY_ICON: u32 = WM_USER + 1;
const WM_OVERLAY_RBUTTONUP: u32 = WM_USER + 2;
const WM_OVERLAY_OPEN_HISTORY: u32 = WM_USER + 3;
const ID_TRAY_TITLE: usize = 1000;
const ID_TRAY_STATUS: usize = 1001;
const ID_TRAY_DOWNLOAD: usize = 1002;
const ID_TRAY_UPLOAD: usize = 1003;
const ID_TRAY_EXIT: usize = 1004;
const ID_TRAY_DIAGNOSTICS: usize = 1005;
const ID_TRAY_AUTOSTART: usize = 1006;
const ID_TRAY_HISTORY: usize = 1007;
const ID_TRAY_SETTINGS: usize = 1008;
const ID_TRAY_TOGGLE_OVERLAY: usize = 1009;
const ID_TRAY_LOCK_OVERLAY: usize = 1010;
const ID_TRAY_TOGGLE_UNITS: usize = 1011;
const ID_TRAY_RESET_OVERLAY_POS: usize = 1012;
const TRAY_TIMER_ID: usize = 1;

static WM_TASKBARCREATED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

thread_local! {
    static TRAY_STATE: std::cell::RefCell<Option<Box<dyn TrayHandler>>> = const { std::cell::RefCell::new(None) };
}

pub struct TrackedSettings {
    pub settings: wsl_traffic_storage::UserSettings,
    pub last_mtime: Option<std::time::SystemTime>,
}

impl TrackedSettings {
    pub fn new(settings: wsl_traffic_storage::UserSettings) -> Self {
        Self {
            settings,
            last_mtime: wsl_traffic_storage::get_settings_modified_time(),
        }
    }

    pub fn save(&mut self) {
        let _ = wsl_traffic_storage::save_settings(&self.settings);
        self.last_mtime = wsl_traffic_storage::get_settings_modified_time();
    }
}

trait TrayHandler {
    fn on_timer(&mut self, hwnd: HWND);
    fn on_tray_icon(&mut self, hwnd: HWND, lparam: LPARAM);
    fn on_command(&mut self, hwnd: HWND, wparam: WPARAM);
    fn on_destroy(&mut self, hwnd: HWND);
    fn on_end_session(&mut self, hwnd: HWND);
    fn set_overlay_hwnd(&mut self, overlay_hwnd: HWND);
    fn snapshot_and_settings(&self) -> (MonitorStateSnapshot, wsl_traffic_storage::UserSettings);
}

pub struct TrayStateImpl<P: NetworkProvider> {
    pub(crate) service: WslTrafficMonitorService<P>,
    pub(crate) settings: std::sync::Arc<std::sync::Mutex<TrackedSettings>>,
    pub(crate) current_icon: Option<HICON>,
    pub(crate) hwnd_overlay: Option<HWND>,
}

impl<P: NetworkProvider> TrayHandler for TrayStateImpl<P> {
    #[allow(unsafe_code)]
    fn on_timer(&mut self, hwnd: HWND) {
        // Hot-reload settings if edited externally (e.g. via Settings... -> settings.json)
        if let Some(mtime) = wsl_traffic_storage::get_settings_modified_time() {
            let needs_reload = self
                .settings
                .lock()
                .is_ok_and(|ts| ts.last_mtime != Some(mtime));
            if needs_reload {
                if let Some(new_settings) = wsl_traffic_storage::load_settings_if_exists() {
                    let old_settings = if let Ok(mut ts) = self.settings.lock() {
                        let prev = ts.settings.clone();
                        ts.settings = new_settings.clone();
                        ts.last_mtime = Some(mtime);
                        Some(prev)
                    } else {
                        None
                    };

                    if let Some(old) = old_settings {
                        if new_settings.run_at_startup != old.run_at_startup {
                            let _ = wsl_traffic_windows::set_autostart(new_settings.run_at_startup);
                        }
                        if new_settings.poll_interval_ms != old.poll_interval_ms {
                            self.service
                                .set_poll_interval(std::time::Duration::from_millis(
                                    new_settings.poll_interval_ms,
                                ));
                            unsafe {
                                let _ = SetTimer(
                                    Some(hwnd),
                                    TRAY_TIMER_ID,
                                    new_settings.poll_interval_ms as u32,
                                    None,
                                );
                            }
                        }
                        if let Some(overlay_hwnd) = self.hwnd_overlay {
                            if new_settings.show_overlay != old.show_overlay {
                                win_overlay::set_overlay_visible(
                                    overlay_hwnd,
                                    new_settings.show_overlay,
                                );
                            }
                            if new_settings.overlay_opacity != old.overlay_opacity {
                                win_overlay::set_overlay_opacity(
                                    overlay_hwnd,
                                    new_settings.overlay_opacity,
                                );
                            }
                        }
                    }
                }
            }
        }

        let snapshot = self.service.get_snapshot();
        let settings = self
            .settings
            .lock()
            .map(|ts| ts.settings.clone())
            .unwrap_or_default();

        let tip_text = if snapshot.status == MonitorState::UnsupportedNetworkingMode {
            "WSL Network Traffic\nUnsupported Mode (Mirrored/VirtioProxy)".to_string()
        } else {
            format!(
                "WSL Network Traffic\nDown: {}\nUp: {}",
                format_speed(snapshot.download_speed, settings.speed_unit),
                format_speed(snapshot.upload_speed, settings.speed_unit)
            )
        };
        let down_compact =
            format_speed_compact_with_unit(snapshot.download_speed, settings.speed_unit);
        let up_compact = format_speed_compact_with_unit(snapshot.upload_speed, settings.speed_unit);

        self.update_tray_icon(hwnd, &tip_text, &down_compact, &up_compact);

        if let Some(overlay_hwnd) = self.hwnd_overlay {
            win_overlay::update_overlay_snapshot(overlay_hwnd, snapshot);
        }
    }

    fn on_tray_icon(&mut self, _hwnd: HWND, lparam: LPARAM) {
        let event = lparam.0 as u32;
        if event == WM_LBUTTONUP {
            self.toggle_overlay();
        }
    }

    #[allow(unsafe_code)]
    fn on_command(&mut self, hwnd: HWND, wparam: WPARAM) {
        let control_id = wparam.0 & 0xffff;
        if control_id == ID_TRAY_EXIT {
            // Post WM_CLOSE asynchronously so WM_COMMAND releases TRAY_STATE before WM_DESTROY runs.
            unsafe {
                let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
        } else if control_id == ID_TRAY_HISTORY {
            win_history::open_history_window(hwnd);
        } else if control_id == ID_TRAY_SETTINGS {
            open_settings(hwnd, &self.settings);
        } else if control_id == ID_TRAY_DIAGNOSTICS {
            export_diagnostics(hwnd);
        } else if control_id == ID_TRAY_AUTOSTART {
            if let Ok(mut ts) = self.settings.lock() {
                ts.settings.run_at_startup = !ts.settings.run_at_startup;
                let enabled = ts.settings.run_at_startup;
                ts.save();
                let _ = wsl_traffic_windows::set_autostart(enabled);
            }
        } else if control_id == ID_TRAY_TOGGLE_OVERLAY {
            self.toggle_overlay();
        } else if control_id == ID_TRAY_LOCK_OVERLAY {
            if let Ok(mut ts) = self.settings.lock() {
                ts.settings.overlay_locked = !ts.settings.overlay_locked;
                ts.save();
            }
            if let Some(overlay_hwnd) = self.hwnd_overlay {
                win_overlay::update_overlay_snapshot(overlay_hwnd, self.service.get_snapshot());
            }
        } else if control_id == ID_TRAY_TOGGLE_UNITS {
            if let Ok(mut ts) = self.settings.lock() {
                ts.settings.speed_unit = match ts.settings.speed_unit {
                    SpeedUnit::Bytes => SpeedUnit::Bits,
                    SpeedUnit::Bits => SpeedUnit::Bytes,
                };
                ts.save();
            }
            self.on_timer(hwnd);
        } else if control_id == ID_TRAY_RESET_OVERLAY_POS {
            if let Ok(mut ts) = self.settings.lock() {
                ts.settings.overlay_x = None;
                ts.settings.overlay_y = None;
                ts.save();
            }
            if let Some(overlay_hwnd) = self.hwnd_overlay {
                win_overlay::reset_overlay_position(overlay_hwnd);
            }
        }
    }

    #[allow(unsafe_code)]
    fn on_destroy(&mut self, _hwnd: HWND) {
        let _ = wsl_traffic_storage::flush_history();
        win_history::close_history_window();
        if let Some(overlay_hwnd) = self.hwnd_overlay.take() {
            unsafe {
                let _ = DestroyWindow(overlay_hwnd);
            }
        }
        if let Some(old_icon) = self.current_icon.take() {
            unsafe {
                let _ = DestroyIcon(old_icon);
            }
        }
        // Safety: calling standard post quit message loop exit.
        unsafe {
            PostQuitMessage(0);
        }
    }

    #[allow(unsafe_code)]
    fn on_end_session(&mut self, hwnd: HWND) {
        let _ = wsl_traffic_storage::flush_history();
        win_history::close_history_window();
        let nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: 1,
            ..Default::default()
        };
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
        }
        if let Some(old_icon) = self.current_icon.take() {
            unsafe {
                let _ = DestroyIcon(old_icon);
            }
        }
    }

    fn set_overlay_hwnd(&mut self, overlay_hwnd: HWND) {
        self.hwnd_overlay = Some(overlay_hwnd);
    }

    fn snapshot_and_settings(&self) -> (MonitorStateSnapshot, wsl_traffic_storage::UserSettings) {
        let snapshot = self.service.get_snapshot();
        let settings = self
            .settings
            .lock()
            .map(|ts| ts.settings.clone())
            .unwrap_or_default();
        (snapshot, settings)
    }
}

impl<P: NetworkProvider> TrayStateImpl<P> {
    fn toggle_overlay(&mut self) {
        let show_overlay = if let Ok(mut ts) = self.settings.lock() {
            ts.settings.show_overlay = !ts.settings.show_overlay;
            ts.save();
            ts.settings.show_overlay
        } else {
            return;
        };
        if let Some(overlay_hwnd) = self.hwnd_overlay {
            win_overlay::set_overlay_visible(overlay_hwnd, show_overlay);
            win_overlay::update_overlay_snapshot(overlay_hwnd, self.service.get_snapshot());
        }
    }

    #[allow(unsafe_code)]
    fn update_tray_icon(&mut self, hwnd: HWND, tip: &str, down_compact: &str, up_compact: &str) {
        let down_text = format!("D {down_compact}");
        let up_text = format!("U {up_compact}");

        let new_icon = create_speed_icon(hwnd, &down_text, &up_text);

        let mut flags = NIF_TIP | NIF_MESSAGE;
        let icon_to_set = if let Some(icon) = new_icon {
            flags |= NIF_ICON;
            icon
        } else {
            HICON(std::ptr::null_mut())
        };

        let mut nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: 1,
            uFlags: flags,
            uCallbackMessage: WM_TRAY_ICON,
            hIcon: icon_to_set,
            ..Default::default()
        };

        let wide: Vec<u16> = tip.encode_utf16().collect();
        let len = wide.len().min(nid.szTip.len() - 1);
        nid.szTip[..len].copy_from_slice(&wide[..len]);
        nid.szTip[len] = 0;

        unsafe {
            let res = Shell_NotifyIconW(NIM_MODIFY, &nid);
            if !res.as_bool() {
                // If NIM_MODIFY failed (e.g. Explorer restarted), attempt to re-add the icon
                let _ = Shell_NotifyIconW(NIM_ADD, &nid);
            }
            if new_icon.is_some() {
                if let Some(old_icon) = self.current_icon.take() {
                    let _ = DestroyIcon(old_icon);
                }
                self.current_icon = new_icon;
            }
        }
    }
}

#[allow(unsafe_code)]
unsafe extern "system" fn WndProc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_TIMER => {
            TRAY_STATE.with(|state| {
                if let Ok(mut guard) = state.try_borrow_mut() {
                    if let Some(handler) = guard.as_mut() {
                        handler.on_timer(hwnd);
                    }
                }
            });
            LRESULT(0)
        }
        WM_TRAY_ICON => {
            if lparam.0 as u32 == WM_RBUTTONUP {
                let data = TRAY_STATE.with(|state| {
                    state
                        .try_borrow()
                        .ok()
                        .and_then(|guard| guard.as_ref().map(|h| h.snapshot_and_settings()))
                });
                if let Some((snapshot, settings)) = data {
                    show_context_menu(hwnd, &snapshot, &settings);
                }
            } else {
                TRAY_STATE.with(|state| {
                    if let Ok(mut guard) = state.try_borrow_mut() {
                        if let Some(handler) = guard.as_mut() {
                            handler.on_tray_icon(hwnd, lparam);
                        }
                    }
                });
            }
            LRESULT(0)
        }
        WM_COMMAND => {
            TRAY_STATE.with(|state| {
                if let Ok(mut guard) = state.try_borrow_mut() {
                    if let Some(handler) = guard.as_mut() {
                        handler.on_command(hwnd, wparam);
                    }
                }
            });
            LRESULT(0)
        }
        WM_OVERLAY_RBUTTONUP => {
            let data = TRAY_STATE.with(|state| {
                state
                    .try_borrow()
                    .ok()
                    .and_then(|guard| guard.as_ref().map(|h| h.snapshot_and_settings()))
            });
            if let Some((snapshot, settings)) = data {
                show_context_menu(hwnd, &snapshot, &settings);
            }
            LRESULT(0)
        }
        WM_OVERLAY_OPEN_HISTORY => {
            win_history::open_history_window(hwnd);
            LRESULT(0)
        }
        WM_DESTROY => {
            TRAY_STATE.with(|state| {
                if let Ok(mut guard) = state.try_borrow_mut() {
                    if let Some(handler) = guard.as_mut() {
                        handler.on_destroy(hwnd);
                    }
                }
            });
            unsafe {
                PostQuitMessage(0);
            }
            LRESULT(0)
        }
        WM_ENDSESSION => {
            if wparam.0 != 0 {
                TRAY_STATE.with(|state| {
                    if let Ok(mut guard) = state.try_borrow_mut() {
                        if let Some(handler) = guard.as_mut() {
                            handler.on_end_session(hwnd);
                        }
                    }
                });
            }
            LRESULT(0)
        }
        _ => {
            let taskbar_msg = WM_TASKBARCREATED.load(std::sync::atomic::Ordering::Relaxed);
            if taskbar_msg != 0 && msg == taskbar_msg {
                TRAY_STATE.with(|state| {
                    if let Ok(mut guard) = state.try_borrow_mut() {
                        if let Some(handler) = guard.as_mut() {
                            handler.on_timer(hwnd);
                        }
                    }
                });
                return LRESULT(0);
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
    }
}

/// Resource id of the application icon embedded by the app crate's build script.
const IDI_APP_ICON: u16 = 1;

/// Announce that the app is running and where to find it.
///
/// The application has no window, no taskbar button and no Alt-Tab entry, and
/// Windows 11 hides newly registered tray icons in the overflow flyout by default.
/// Launching it therefore looks like nothing happened at all, which reads as a
/// failed start rather than a background service. One balloon on startup is the
/// convention for tray-only applications and costs nothing if the user has
/// notifications suppressed.
#[allow(unsafe_code)]
fn show_startup_balloon(hwnd: HWND) {
    use windows::Win32::UI::Shell::{NIF_INFO, NIIF_INFO};

    let mut nid = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        uFlags: NIF_INFO,
        dwInfoFlags: NIIF_INFO,
        ..Default::default()
    };

    copy_wide(&mut nid.szInfoTitle, "WSL Traffic Monitor is running");
    copy_wide(
        &mut nid.szInfo,
        "It lives in the system tray. Click the arrow next to the clock if you \
         cannot see it, then right-click the icon for history, settings and exit.",
    );

    unsafe {
        let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
    }
}

/// Copy a string into a fixed-size UTF-16 buffer, truncating and null-terminating.
fn copy_wide(dst: &mut [u16], text: &str) {
    let wide: Vec<u16> = text.encode_utf16().collect();
    let len = wide.len().min(dst.len() - 1);
    dst[..len].copy_from_slice(&wide[..len]);
    dst[len] = 0;
}

/// Load the embedded application icon, falling back to the system default.
///
/// This is the icon shown in Alt-Tab, the taskbar and the window's own frame. The
/// tray icon itself is rendered per tick by `create_speed_icon`. The fallback keeps
/// the UI usable if the executable was built without embedded resources.
#[allow(unsafe_code)]
pub(crate) fn load_app_icon(instance: windows::Win32::Foundation::HINSTANCE) -> HICON {
    unsafe {
        LoadIconW(Some(instance), PCWSTR(IDI_APP_ICON as *const u16))
            .or_else(|_| LoadIconW(None, IDI_APPLICATION))
            .unwrap_or(HICON(std::ptr::null_mut()))
    }
}

/// Render the speed readout into a 32bpp icon with a real per-pixel alpha channel.
///
/// A colour bitmap plus a 1bpp mask cannot express partial coverage, so the icon was
/// previously an opaque tile: on a light taskbar it read as a black box next to every
/// other tray glyph. GDI text routines do not write alpha, so the glyphs are drawn in
/// white onto a zeroed buffer and the coverage of each pixel is recovered from its
/// brightness, then recoloured and premultiplied.
#[allow(unsafe_code)]
fn create_speed_icon(hwnd: HWND, down_text: &str, up_text: &str) -> Option<HICON> {
    use windows::Win32::Foundation::RECT;
    use windows::Win32::Graphics::Gdi::{
        ANTIALIASED_QUALITY, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateBitmap,
        CreateCompatibleDC, CreateDIBSection, CreateFontW, DIB_RGB_COLORS, DT_CENTER,
        DT_SINGLELINE, DT_VCENTER, DeleteDC, DeleteObject, DrawTextW, FONT_CHARSET,
        FONT_CLIP_PRECISION, FONT_OUTPUT_PRECISION, FW_BOLD, HGDIOBJ, SelectObject, SetBkMode,
        SetTextColor, TRANSPARENT,
    };
    use windows::Win32::UI::WindowsAndMessaging::{CreateIconIndirect, ICONINFO};

    unsafe {
        let dpi = {
            let d = GetDpiForWindow(hwnd);
            if d == 0 { 96 } else { d }
        };
        let width = {
            let w = GetSystemMetricsForDpi(SM_CXSMICON, dpi);
            if w <= 0 { 32 } else { w.clamp(16, 64) }
        };
        let height = {
            let h = GetSystemMetricsForDpi(SM_CYSMICON, dpi);
            if h <= 0 { 32 } else { h.clamp(16, 64) }
        };

        let hdc_mem = CreateCompatibleDC(None);
        if hdc_mem.is_invalid() {
            return None;
        }

        // Negative height requests a top-down DIB so row 0 is the top scanline.
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: u32::try_from(std::mem::size_of::<BITMAPINFOHEADER>()).unwrap_or(40),
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };

        let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
        let Ok(hbm_color) = CreateDIBSection(
            Some(hdc_mem),
            &raw const bmi,
            DIB_RGB_COLORS,
            &raw mut bits,
            None,
            0,
        ) else {
            let _ = DeleteDC(hdc_mem);
            return None;
        };

        // The mask is ignored for 32bpp alpha icons but ICONINFO still requires one.
        // Win32 1bpp bitmaps align each scanline to 16-bit (2-byte) boundaries.
        let mask_stride = (((width + 15) / 16) * 2) as usize;
        let mask_bytes = vec![0u8; mask_stride * height as usize];
        let hbm_mask = CreateBitmap(width, height, 1, 1, Some(mask_bytes.as_ptr().cast()));

        if hbm_color.is_invalid() || hbm_mask.is_invalid() || bits.is_null() {
            if !hbm_color.is_invalid() {
                let _ = DeleteObject(hbm_color.into());
            }
            if !hbm_mask.is_invalid() {
                let _ = DeleteObject(hbm_mask.into());
            }
            let _ = DeleteDC(hdc_mem);
            return None;
        }

        let pixel_count = (width * height) as usize;
        let pixels = std::slice::from_raw_parts_mut(bits.cast::<u32>(), pixel_count);
        pixels.fill(0);

        let old_bm = SelectObject(hdc_mem, hbm_color.into());
        let _ = SetBkMode(hdc_mem, TRANSPARENT);

        // ClearType writes subpixel colour fringes that cannot be reduced to a single
        // coverage value; greyscale antialiasing keeps brightness proportional to coverage.
        let font_height = -((height * 13) / 32).max(8);
        let font_name: Vec<u16> = "Segoe UI".encode_utf16().chain(Some(0)).collect();
        let hfont = CreateFontW(
            font_height,
            0,
            0,
            0,
            FW_BOLD.0 as i32,
            0,
            0,
            0,
            FONT_CHARSET(0),
            FONT_OUTPUT_PRECISION(0),
            FONT_CLIP_PRECISION(0),
            ANTIALIASED_QUALITY,
            0,
            PCWSTR(font_name.as_ptr()),
        );
        let old_font = SelectObject(hdc_mem, hfont.into());

        // Draw both rows in white; colour is applied per pixel afterwards.
        let _ = SetTextColor(hdc_mem, windows::Win32::Foundation::COLORREF(0x00FF_FFFF));

        let mut rect_down = RECT {
            left: 0,
            top: 0,
            right: width,
            bottom: height / 2,
        };
        let mut down_wide: Vec<u16> = down_text.encode_utf16().chain(Some(0)).collect();
        let down_len = down_wide.len() - 1;
        let _ = DrawTextW(
            hdc_mem,
            &mut down_wide[..down_len],
            &mut rect_down,
            DT_CENTER | DT_SINGLELINE | DT_VCENTER,
        );

        let mut rect_up = RECT {
            left: 0,
            top: height / 2,
            right: width,
            bottom: height,
        };
        let mut up_wide: Vec<u16> = up_text.encode_utf16().chain(Some(0)).collect();
        let up_len = up_wide.len() - 1;
        let _ = DrawTextW(
            hdc_mem,
            &mut up_wide[..up_len],
            &mut rect_up,
            DT_CENTER | DT_SINGLELINE | DT_VCENTER,
        );

        // Detach the DIB before touching its pixels so GDI has flushed its writes.
        let _ = SelectObject(hdc_mem, old_font);
        let _ = DeleteObject(hfont.into());
        let _ = SelectObject(hdc_mem, old_bm as HGDIOBJ);
        let _ = DeleteDC(hdc_mem);

        icon_math::colourise_coverage(pixels, width as usize, height as usize);

        let icon_info = ICONINFO {
            fIcon: true.into(),
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: hbm_mask,
            hbmColor: hbm_color,
        };
        let hicon = CreateIconIndirect(&icon_info).ok();

        let _ = DeleteObject(hbm_color.into());
        let _ = DeleteObject(hbm_mask.into());

        hicon
    }
}

#[allow(unsafe_code)]
fn get_or_load_uxtheme() -> Option<windows::Win32::Foundation::HMODULE> {
    use windows::Win32::System::LibraryLoader::{GetModuleHandleW, LoadLibraryW};

    // Safety: uxtheme.dll is intentionally kept loaded for the process lifetime so
    // g_preferredAppMode is not reset when the refcount drops to zero.
    unsafe {
        GetModuleHandleW(w!("uxtheme.dll"))
            .or_else(|_| LoadLibraryW(w!("uxtheme.dll")))
            .ok()
    }
}

#[allow(unsafe_code)]
fn enable_dark_context_menus() {
    use windows::Win32::System::LibraryLoader::GetProcAddress;
    use windows::core::PCSTR;

    let Some(hmod) = get_or_load_uxtheme() else {
        return;
    };

    // Safety: uxtheme.dll ordinals 135 (SetPreferredAppMode) and 136 (FlushMenuThemes)
    // are stable entry points on Windows 10 1903+ / Windows 11. Failure to resolve
    // them is ignored so older builds keep standard light menus.
    unsafe {
        if let Some(set_mode) = GetProcAddress(hmod, PCSTR(135usize as *const u8)) {
            let func = std::mem::transmute::<
                unsafe extern "system" fn() -> isize,
                unsafe extern "system" fn(i32) -> i32,
            >(set_mode);
            let _ = func(2); // ForceDark
        }
        if let Some(flush) = GetProcAddress(hmod, PCSTR(136usize as *const u8)) {
            let func = std::mem::transmute::<
                unsafe extern "system" fn() -> isize,
                unsafe extern "system" fn(),
            >(flush);
            func();
        }
    }
}

#[allow(unsafe_code)]
fn enable_dark_mode_for_window(hwnd: HWND) {
    use windows::Win32::Graphics::Dwm::{DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute};
    use windows::Win32::System::LibraryLoader::GetProcAddress;
    use windows::core::PCSTR;

    // Safety: uxtheme.dll ordinals 133 (AllowDarkModeForWindow) and 136 (FlushMenuThemes)
    // and DWMWA_USE_IMMERSIVE_DARK_MODE opt the tray owner window into dark popup menus.
    unsafe {
        if let Some(hmod) = get_or_load_uxtheme() {
            if let Some(allow_dark) = GetProcAddress(hmod, PCSTR(133usize as *const u8)) {
                let func = std::mem::transmute::<
                    unsafe extern "system" fn() -> isize,
                    unsafe extern "system" fn(HWND, i32) -> i32,
                >(allow_dark);
                let _ = func(hwnd, 1);
            }
            if let Some(flush) = GetProcAddress(hmod, PCSTR(136usize as *const u8)) {
                let func = std::mem::transmute::<
                    unsafe extern "system" fn() -> isize,
                    unsafe extern "system" fn(),
                >(flush);
                func();
            }
        }

        let dark: i32 = 1;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            std::ptr::from_ref(&dark).cast(),
            u32::try_from(std::mem::size_of_val(&dark)).unwrap_or(4),
        );
    }
}

#[allow(unsafe_code)]
fn show_context_menu(
    hwnd: HWND,
    snapshot: &MonitorStateSnapshot,
    settings: &wsl_traffic_storage::UserSettings,
) {
    let download_str = format!(
        "Download: {}",
        format_speed(snapshot.download_speed, settings.speed_unit)
    );
    let upload_str = format!(
        "Upload: {}",
        format_speed(snapshot.upload_speed, settings.speed_unit)
    );
    let status_label = match snapshot.status {
        MonitorState::Active => "Active",
        MonitorState::Disconnected => "Offline (Waiting for WSL)",
        MonitorState::UnsupportedNetworkingMode => "Unsupported Networking Mode",
    };
    let status_str = format!("Status: {status_label}");

    unsafe {
        // Safety: Creating context popup menu. Handle is verified and closed by standard TrackPopupMenu flow.
        let Ok(hmenu) = CreatePopupMenu() else {
            return;
        };

        let title_wide: Vec<u16> = "WSL Traffic Monitor"
            .encode_utf16()
            .chain(Some(0))
            .collect();
        let _ = AppendMenuW(
            hmenu,
            MF_STRING | MF_GRAYED,
            ID_TRAY_TITLE,
            PCWSTR(title_wide.as_ptr()),
        );

        let _ = AppendMenuW(hmenu, MF_SEPARATOR, 0, PCWSTR::null());

        let status_wide: Vec<u16> = status_str.encode_utf16().chain(Some(0)).collect();
        let _ = AppendMenuW(
            hmenu,
            MF_STRING | MF_GRAYED,
            ID_TRAY_STATUS,
            PCWSTR(status_wide.as_ptr()),
        );

        let down_wide: Vec<u16> = download_str.encode_utf16().chain(Some(0)).collect();
        let _ = AppendMenuW(
            hmenu,
            MF_STRING | MF_GRAYED,
            ID_TRAY_DOWNLOAD,
            PCWSTR(down_wide.as_ptr()),
        );

        let up_wide: Vec<u16> = upload_str.encode_utf16().chain(Some(0)).collect();
        let _ = AppendMenuW(
            hmenu,
            MF_STRING | MF_GRAYED,
            ID_TRAY_UPLOAD,
            PCWSTR(up_wide.as_ptr()),
        );

        let _ = AppendMenuW(hmenu, MF_SEPARATOR, 0, PCWSTR::null());

        let history_wide: Vec<u16> = "View Usage History..."
            .encode_utf16()
            .chain(Some(0))
            .collect();
        let _ = AppendMenuW(
            hmenu,
            MF_STRING,
            ID_TRAY_HISTORY,
            PCWSTR(history_wide.as_ptr()),
        );

        let diag_wide: Vec<u16> = "Export Diagnostics..."
            .encode_utf16()
            .chain(Some(0))
            .collect();
        let _ = AppendMenuW(
            hmenu,
            MF_STRING,
            ID_TRAY_DIAGNOSTICS,
            PCWSTR(diag_wide.as_ptr()),
        );

        let autostart_text = if settings.run_at_startup {
            "✓ Run at Startup"
        } else {
            "Run at Startup"
        };
        let autostart_wide: Vec<u16> = autostart_text.encode_utf16().chain(Some(0)).collect();
        let _ = AppendMenuW(
            hmenu,
            MF_STRING,
            ID_TRAY_AUTOSTART,
            PCWSTR(autostart_wide.as_ptr()),
        );

        let overlay_text = if settings.show_overlay {
            "✓ Show Floating Overlay"
        } else {
            "Show Floating Overlay"
        };
        let overlay_wide: Vec<u16> = overlay_text.encode_utf16().chain(Some(0)).collect();
        let _ = AppendMenuW(
            hmenu,
            MF_STRING,
            ID_TRAY_TOGGLE_OVERLAY,
            PCWSTR(overlay_wide.as_ptr()),
        );

        let lock_text = if settings.overlay_locked {
            "✓ Lock Overlay Position"
        } else {
            "Lock Overlay Position"
        };
        let lock_wide: Vec<u16> = lock_text.encode_utf16().chain(Some(0)).collect();
        let _ = AppendMenuW(
            hmenu,
            MF_STRING,
            ID_TRAY_LOCK_OVERLAY,
            PCWSTR(lock_wide.as_ptr()),
        );

        let reset_pos_wide: Vec<u16> = "Reset Overlay Position"
            .encode_utf16()
            .chain(Some(0))
            .collect();
        let _ = AppendMenuW(
            hmenu,
            MF_STRING,
            ID_TRAY_RESET_OVERLAY_POS,
            PCWSTR(reset_pos_wide.as_ptr()),
        );

        let units_text = if settings.speed_unit == SpeedUnit::Bits {
            "✓ Use Bits (Mbps)"
        } else {
            "Use Bits (Mbps)"
        };
        let units_wide: Vec<u16> = units_text.encode_utf16().chain(Some(0)).collect();
        let _ = AppendMenuW(
            hmenu,
            MF_STRING,
            ID_TRAY_TOGGLE_UNITS,
            PCWSTR(units_wide.as_ptr()),
        );

        let settings_wide: Vec<u16> = "Settings...".encode_utf16().chain(Some(0)).collect();
        let _ = AppendMenuW(
            hmenu,
            MF_STRING,
            ID_TRAY_SETTINGS,
            PCWSTR(settings_wide.as_ptr()),
        );

        let _ = AppendMenuW(hmenu, MF_SEPARATOR, 0, PCWSTR::null());

        let exit_wide: Vec<u16> = "Exit".encode_utf16().chain(Some(0)).collect();
        let _ = AppendMenuW(hmenu, MF_STRING, ID_TRAY_EXIT, PCWSTR(exit_wide.as_ptr()));

        let mut pos = windows::Win32::Foundation::POINT::default();
        let _ = GetCursorPos(&mut pos);

        // Required call to permit keyboard focus and click-away dismiss on tray menus.
        let _ = SetForegroundWindow(hwnd);
        let _ = TrackPopupMenu(
            hmenu,
            TPM_BOTTOMALIGN | TPM_LEFTALIGN,
            pos.x,
            pos.y,
            Some(0),
            hwnd,
            None,
        );
        let _ = PostMessageW(Some(hwnd), 0, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(hmenu);
    }
}

use crate::UiError;

/// Start the Win32 message loop window and load the tray notification icon.
#[allow(unsafe_code)]
pub fn run_tray_ui<P: NetworkProvider>(
    service: WslTrafficMonitorService<P>,
    settings: wsl_traffic_storage::UserSettings,
) -> Result<(), UiError> {
    let initial_poll_interval_ms = settings.poll_interval_ms;
    let should_show_welcome = !settings.has_shown_welcome;
    let shared_settings =
        std::sync::Arc::new(std::sync::Mutex::new(TrackedSettings::new(settings)));

    TRAY_STATE.with(|state| {
        *state.borrow_mut() = Some(Box::new(TrayStateImpl {
            service,
            settings: shared_settings.clone(),
            current_icon: None,
            hwnd_overlay: None,
        }));
    });

    unsafe {
        // Enable Per-Monitor V2 DPI Awareness for crisp, un-scaled text and windows
        let _ = windows::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(
            windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        );
        enable_dark_context_menus();

        // Register TaskbarCreated message to survive Explorer restarts
        let taskbar_msg = RegisterWindowMessageW(w!("TaskbarCreated"));
        WM_TASKBARCREATED.store(taskbar_msg, std::sync::atomic::Ordering::Relaxed);

        // Safety: retrieves module handle for the current running process to register window class.
        let instance = windows::Win32::System::LibraryLoader::GetModuleHandleW(PCWSTR::null())
            .map_err(|e| UiError::WindowCreationFailed {
                details: format!("GetModuleHandleW failed: {e}"),
            })?;

        let class_name: Vec<u16> = "WSLTrafficMonitorClass"
            .encode_utf16()
            .chain(Some(0))
            .collect();

        let wnd_class = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(WndProc),
            hInstance: instance.into(),
            lpszClassName: PCWSTR(class_name.as_ptr()),
            hIcon: load_app_icon(instance.into()),
            ..Default::default()
        };

        // Safety: registers class for the utility window.
        let atom = RegisterClassW(&wnd_class);
        if atom == 0 {
            return Err(UiError::WindowClassRegistrationFailed {
                details: "RegisterClassW returned 0".to_string(),
            });
        }

        // Safety: CreateWindowExW creates a hidden window to anchor standard messages.
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            PCWSTR(class_name.as_ptr()),
            w!("WSL Traffic Monitor Utility Window"),
            WS_OVERLAPPEDWINDOW,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            None,
            None,
            Some(windows::Win32::Foundation::HINSTANCE(instance.0)),
            None,
        )
        .map_err(|e| UiError::WindowCreationFailed {
            details: format!("{e}"),
        })?;

        enable_dark_mode_for_window(hwnd);

        // Create the floating display overlay window
        if let Ok(overlay_hwnd) = win_overlay::create_overlay_window(hwnd, &shared_settings) {
            TRAY_STATE.with(|state| {
                if let Ok(mut guard) = state.try_borrow_mut() {
                    if let Some(handler) = guard.as_mut() {
                        handler.set_overlay_hwnd(overlay_hwnd);
                    }
                }
            });
        }

        let mut nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: 1,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
            uCallbackMessage: WM_TRAY_ICON,
            hIcon: load_app_icon(instance.into()),
            ..Default::default()
        };
        let tip_wide: Vec<u16> = "WSL Traffic Monitor starting...".encode_utf16().collect();
        let len = tip_wide.len().min(nid.szTip.len() - 1);
        nid.szTip[..len].copy_from_slice(&tip_wide[..len]);
        nid.szTip[len] = 0;

        // Safety: Shell_NotifyIconW mounts the notification icon in the tray.
        let res = Shell_NotifyIconW(NIM_ADD, &nid);
        if !res.as_bool() {
            return Err(UiError::TrayIconInitializationFailed);
        }

        if should_show_welcome {
            show_startup_balloon(hwnd);
            if let Ok(mut ts) = shared_settings.lock() {
                ts.settings.has_shown_welcome = true;
                ts.save();
            }
        }

        // Safety: SetTimer schedules polling-aligned ticks in WndProc timer.
        let timer = SetTimer(
            Some(hwnd),
            TRAY_TIMER_ID,
            initial_poll_interval_ms as u32,
            None,
        );
        if timer == 0 {
            let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
            return Err(UiError::WindowCreationFailed {
                details: "Failed to create timer".to_string(),
            });
        }

        let mut msg = windows::Win32::UI::WindowsAndMessaging::MSG::default();
        // Safety: standard Win32 message pump processing; exit on 0 (WM_QUIT) or -1 (error).
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        // Safety: standard timer and tray icon resource release.
        let _ = KillTimer(Some(hwnd), TRAY_TIMER_ID);
        let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
    }

    TRAY_STATE.with(|state| {
        *state.borrow_mut() = None;
    });

    Ok(())
}

fn export_diagnostics(hwnd: HWND) {
    match wsl_traffic_diagnostics::generate_report() {
        Ok(report) => {
            let text = wsl_traffic_diagnostics::format_report_as_text(&report);
            if let Some(proj) =
                directories::ProjectDirs::from("com", "wsl-traffic-monitor", "WSL Traffic Monitor")
            {
                let path = proj.config_dir().join("diagnostics_report.txt");
                if let Some(parent) = path.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                if std::fs::write(&path, &text).is_ok() {
                    let msg = format!(
                        "Diagnostics report exported successfully to:\n{}",
                        path.to_string_lossy()
                    );
                    show_message_box(hwnd, &msg, "Diagnostics Exported", false);
                    return;
                }
            }
            show_message_box(
                hwnd,
                "Failed to write diagnostics report file.",
                "Export Error",
                true,
            );
        }
        Err(e) => {
            let msg = format!("Failed to generate diagnostics report:\n{e}");
            show_message_box(hwnd, &msg, "Export Error", true);
        }
    }
}

#[allow(unsafe_code)]
fn show_message_box(hwnd: HWND, message: &str, title: &str, is_error: bool) {
    use windows::Win32::UI::WindowsAndMessaging::{
        MB_ICONERROR, MB_ICONINFORMATION, MB_OK, MessageBoxW,
    };
    let msg_wide: Vec<u16> = message.encode_utf16().chain(Some(0)).collect();
    let title_wide: Vec<u16> = title.encode_utf16().chain(Some(0)).collect();
    let flags = if is_error {
        MB_ICONERROR
    } else {
        MB_ICONINFORMATION
    } | MB_OK;
    unsafe {
        let _ = MessageBoxW(
            Some(hwnd),
            PCWSTR(msg_wide.as_ptr()),
            PCWSTR(title_wide.as_ptr()),
            flags,
        );
    }
}

#[allow(unsafe_code)]
fn open_settings(hwnd: HWND, tracked: &std::sync::Arc<std::sync::Mutex<TrackedSettings>>) {
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOW;

    if let Some(path) = wsl_traffic_storage::get_settings_path() {
        if !path.exists() {
            if let Ok(mut ts) = tracked.lock() {
                ts.save();
            }
        }
        let file_wide: Vec<u16> = path
            .to_string_lossy()
            .encode_utf16()
            .chain(Some(0))
            .collect();
        let op_wide: Vec<u16> = "open".encode_utf16().chain(Some(0)).collect();
        unsafe {
            let _ = ShellExecuteW(
                Some(hwnd),
                PCWSTR(op_wide.as_ptr()),
                PCWSTR(file_wide.as_ptr()),
                PCWSTR::null(),
                PCWSTR::null(),
                SW_SHOW,
            );
        }
    }
}
