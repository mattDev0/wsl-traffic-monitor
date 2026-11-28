//! Floating display overlay window implementation for Windows.
#![cfg(windows)]
#![allow(non_snake_case)]
#![allow(
    clippy::borrow_as_ptr,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::match_same_arms,
    clippy::too_many_lines,
    clippy::unreadable_literal
)]

use std::cell::RefCell;
use std::sync::{Arc, Mutex};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWMWA_BORDER_COLOR, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CLEARTYPE_QUALITY, CreateCompatibleBitmap, CreateCompatibleDC, CreateFontW,
    CreatePen, CreateSolidBrush, DT_CENTER, DT_LEFT, DT_RIGHT, DT_SINGLELINE, DT_VCENTER, DeleteDC,
    DeleteObject, DrawTextW, Ellipse, EndPaint, FONT_CHARSET, FONT_CLIP_PRECISION,
    FONT_OUTPUT_PRECISION, FW_BOLD, FW_SEMIBOLD, FillRect, GetStockObject, LineTo,
    MONITOR_DEFAULTTONULL, MonitorFromRect, MoveToEx, NULL_BRUSH, NULL_PEN, PAINTSTRUCT, PS_SOLID,
    Polyline, Rectangle, SRCCOPY, SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
};
use windows::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture;
use windows::Win32::UI::WindowsAndMessaging::{
    CS_DBLCLKS, CS_HREDRAW, CS_VREDRAW, DefWindowProcW, GetClientRect, GetSystemMetrics,
    GetWindowRect, HTCAPTION, HTCLIENT, HWND_TOPMOST, IDC_ARROW, IDC_SIZEALL, LWA_ALPHA,
    LoadCursorW, PostMessageW, RegisterClassW, SM_CXSCREEN, SM_CYSCREEN, SPI_GETWORKAREA, SW_HIDE,
    SW_SHOW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SendMessageW, SetCursor,
    SetLayeredWindowAttributes, SetWindowPos, ShowWindow, SystemParametersInfoW, WM_DESTROY,
    WM_DPICHANGED, WM_ERASEBKGND, WM_EXITSIZEMOVE, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN,
    WM_NCLBUTTONDOWN, WM_PAINT, WM_RBUTTONUP, WM_SETCURSOR, WM_USER, WNDCLASSW, WS_EX_LAYERED,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{PCWSTR, w};
use wsl_traffic_core::{MeasurementConfidence, SpeedUnit, format_speed};
use wsl_traffic_monitor::{MonitorState, MonitorStateSnapshot};

use crate::UiError;
use crate::chart_math::{SPARKLINE_CAPACITY, SparklineBuffer};
use crate::win_tray::TrackedSettings;

const BASE_OVERLAY_WIDTH: i32 = 224;
const BASE_OVERLAY_HEIGHT: i32 = 98;
const WM_OVERLAY_RBUTTONUP: u32 = WM_USER + 2;
const WM_OVERLAY_OPEN_HISTORY: u32 = WM_USER + 3;

thread_local! {
    static OVERLAY_DATA: RefCell<Option<OverlayData>> = const { RefCell::new(None) };
}

pub struct OverlayData {
    pub hwnd_tray: HWND,
    pub snapshot: MonitorStateSnapshot,
    pub settings: Arc<Mutex<TrackedSettings>>,
    pub sparkline: SparklineBuffer,
}

const fn scale_px(px: i32, dpi: u32) -> i32 {
    ((px * dpi as i32) + 48) / 96
}

#[allow(unsafe_code)]
fn get_dpi_for_window(hwnd: HWND) -> u32 {
    unsafe {
        let dpi = windows::Win32::UI::HiDpi::GetDpiForWindow(hwnd);
        if dpi == 0 { 96 } else { dpi }
    }
}

#[allow(unsafe_code)]
fn get_primary_work_area() -> RECT {
    unsafe {
        let mut work_rect = RECT::default();
        if SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some(std::ptr::from_mut(&mut work_rect).cast()),
            windows::Win32::UI::WindowsAndMessaging::SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
        .is_ok()
        {
            work_rect
        } else {
            RECT {
                left: 0,
                top: 0,
                right: GetSystemMetrics(SM_CXSCREEN),
                bottom: GetSystemMetrics(SM_CYSCREEN),
            }
        }
    }
}

#[allow(unsafe_code)]
fn apply_dwm_styling(hwnd: HWND) {
    unsafe {
        let corner = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            std::ptr::from_ref(&corner).cast(),
            u32::try_from(std::mem::size_of_val(&corner)).unwrap_or(4),
        );
        let border_color: u32 = 0x004A_382F;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_BORDER_COLOR,
            std::ptr::from_ref(&border_color).cast(),
            u32::try_from(std::mem::size_of_val(&border_color)).unwrap_or(4),
        );
    }
}

/// Create the floating overlay window.
#[allow(unsafe_code)]
pub fn create_overlay_window(
    hwnd_tray: HWND,
    shared_settings: &Arc<Mutex<TrackedSettings>>,
) -> Result<HWND, UiError> {
    let settings = shared_settings
        .lock()
        .map_err(|_| UiError::WindowCreationFailed {
            details: "Failed to lock settings".to_string(),
        })?
        .settings
        .clone();
    let instance = unsafe { windows::Win32::System::LibraryLoader::GetModuleHandleW(None) }
        .map_err(|e| UiError::WindowCreationFailed {
            details: format!("GetModuleHandleW failed: {e}"),
        })?;

    let class_name = w!("WSLTrafficOverlayClass");

    let wnd_class = WNDCLASSW {
        style: CS_HREDRAW | CS_VREDRAW | CS_DBLCLKS,
        lpfnWndProc: Some(WndProcOverlay),
        hInstance: instance.into(),
        lpszClassName: class_name,
        ..Default::default()
    };

    unsafe {
        RegisterClassW(&wnd_class);
    }

    let dpi = unsafe {
        let d = windows::Win32::UI::HiDpi::GetDpiForSystem();
        if d == 0 { 96 } else { d }
    };

    let overlay_w = scale_px(BASE_OVERLAY_WIDTH, dpi);
    let overlay_h = scale_px(BASE_OVERLAY_HEIGHT, dpi);
    let work_area = get_primary_work_area();
    let margin = scale_px(18, dpi);
    let default_x = work_area.right - overlay_w - margin;
    let default_y = work_area.bottom - overlay_h - margin;

    let (x, y) = if let (Some(ox), Some(oy)) = (settings.overlay_x, settings.overlay_y) {
        let check_rect = RECT {
            left: ox,
            top: oy,
            right: ox + overlay_w,
            bottom: oy + overlay_h,
        };
        let hmon = unsafe { MonitorFromRect(&check_rect, MONITOR_DEFAULTTONULL) };
        if hmon.0.is_null() {
            (default_x, default_y)
        } else {
            (ox, oy)
        }
    } else {
        (default_x, default_y)
    };

    let hwnd = unsafe {
        windows::Win32::UI::WindowsAndMessaging::CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED,
            class_name,
            w!("WSL Traffic Overlay"),
            WS_POPUP,
            x,
            y,
            overlay_w,
            overlay_h,
            None,
            None,
            Some(windows::Win32::Foundation::HINSTANCE(instance.0)),
            None,
        )
    }
    .map_err(|e| UiError::WindowCreationFailed {
        details: format!("Failed to create overlay window: {e}"),
    })?;

    apply_dwm_styling(hwnd);

    // If the target monitor has a different DPI from the primary/system DPI, resize to match.
    let actual_dpi = get_dpi_for_window(hwnd);
    if actual_dpi != dpi {
        let scaled_w = scale_px(BASE_OVERLAY_WIDTH, actual_dpi);
        let scaled_h = scale_px(BASE_OVERLAY_HEIGHT, actual_dpi);
        unsafe {
            let _ = SetWindowPos(
                hwnd,
                None,
                0,
                0,
                scaled_w,
                scaled_h,
                SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }

    // Store state
    OVERLAY_DATA.with(|data| {
        *data.borrow_mut() = Some(OverlayData {
            hwnd_tray,
            snapshot: MonitorStateSnapshot {
                download_speed: 0.0,
                upload_speed: 0.0,
                status: MonitorState::Disconnected,
                confidence: MeasurementConfidence::Unsupported,
                error_state: None,
            },
            settings: shared_settings.clone(),
            sparkline: SparklineBuffer::new(),
        });
    });

    // Set initial opacity (0-255 scale from percentage)
    let alpha = ((u32::from(settings.overlay_opacity) * 255) / 100) as u8;
    unsafe {
        let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), alpha, LWA_ALPHA);
    }

    if settings.show_overlay {
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOW);
        }
    }

    Ok(hwnd)
}

/// Update telemetry and trigger repaint for the overlay window.
#[allow(unsafe_code)]
pub fn update_overlay_snapshot(hwnd: HWND, snapshot: MonitorStateSnapshot) {
    OVERLAY_DATA.with(|data| {
        if let Some(d) = data.borrow_mut().as_mut() {
            d.sparkline
                .push(snapshot.download_speed, snapshot.upload_speed);
            d.snapshot = snapshot;
        }
    });

    unsafe {
        let _ = windows::Win32::Graphics::Gdi::InvalidateRect(Some(hwnd), None, false);
    }
}

/// Reset the floating overlay back to its default bottom-right work-area position.
#[allow(unsafe_code)]
pub fn reset_overlay_position(hwnd: HWND) {
    let mut rect = RECT::default();
    if unsafe { GetWindowRect(hwnd, &mut rect) }.is_err() {
        return;
    }
    let width = rect.right - rect.left;
    let height = rect.bottom - rect.top;
    let dpi = get_dpi_for_window(hwnd);
    let margin = scale_px(18, dpi);
    let work_area = get_primary_work_area();
    let x = work_area.right - width - margin;
    let y = work_area.bottom - height - margin;

    unsafe {
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            x,
            y,
            0,
            0,
            SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
}

/// Set overlay visibility.
#[allow(unsafe_code)]
pub fn set_overlay_visible(hwnd: HWND, visible: bool) {
    unsafe {
        let _ = ShowWindow(hwnd, if visible { SW_SHOW } else { SW_HIDE });
    }
}

/// Set overlay opacity (50-100%).
#[allow(unsafe_code)]
pub fn set_overlay_opacity(hwnd: HWND, opacity: u8) {
    let clamped = opacity.clamp(
        wsl_traffic_storage::MIN_OVERLAY_OPACITY,
        wsl_traffic_storage::MAX_OVERLAY_OPACITY,
    );
    let alpha = ((u32::from(clamped) * 255) / 100) as u8;
    unsafe {
        let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), alpha, LWA_ALPHA);
    }
}

fn is_overlay_locked() -> bool {
    OVERLAY_DATA.with(|data| {
        data.borrow()
            .as_ref()
            .and_then(|d| d.settings.lock().ok().map(|s| s.settings.overlay_locked))
            .unwrap_or(false)
    })
}

#[allow(unsafe_code)]
unsafe extern "system" fn WndProcOverlay(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_SETCURSOR => {
            let hit = u32::try_from(lparam.0 & 0xFFFF).unwrap_or(0);
            if hit == HTCLIENT {
                let cursor_id = if is_overlay_locked() {
                    IDC_ARROW
                } else {
                    IDC_SIZEALL
                };
                unsafe {
                    if let Ok(hcur) = LoadCursorW(None, cursor_id) {
                        let _ = SetCursor(Some(hcur));
                    }
                }
                return LRESULT(1);
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }

        WM_LBUTTONDOWN => {
            if !is_overlay_locked() {
                unsafe {
                    let _ = ReleaseCapture();
                    let _ = SendMessageW(
                        hwnd,
                        WM_NCLBUTTONDOWN,
                        Some(WPARAM(HTCAPTION as usize)),
                        Some(LPARAM(0)),
                    );
                }
                return LRESULT(0);
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }

        WM_LBUTTONDBLCLK => {
            let hwnd_tray = OVERLAY_DATA.with(|data| data.borrow().as_ref().map(|d| d.hwnd_tray));
            if let Some(tray_hwnd) = hwnd_tray {
                unsafe {
                    let _ = PostMessageW(
                        Some(tray_hwnd),
                        WM_OVERLAY_OPEN_HISTORY,
                        WPARAM(0),
                        LPARAM(0),
                    );
                }
            }
            LRESULT(0)
        }

        WM_EXITSIZEMOVE => {
            let mut rect = RECT::default();
            if unsafe { GetWindowRect(hwnd, &mut rect) }.is_ok() {
                OVERLAY_DATA.with(|data| {
                    if let Some(d) = data.borrow_mut().as_mut() {
                        if let Ok(mut ts) = d.settings.lock() {
                            ts.settings.overlay_x = Some(rect.left);
                            ts.settings.overlay_y = Some(rect.top);
                            ts.save();
                        }
                    }
                });
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }

        WM_DPICHANGED => {
            let suggested_rect = unsafe { *(lparam.0 as *const RECT) };
            unsafe {
                let _ = SetWindowPos(
                    hwnd,
                    Some(HWND_TOPMOST),
                    suggested_rect.left,
                    suggested_rect.top,
                    suggested_rect.right - suggested_rect.left,
                    suggested_rect.bottom - suggested_rect.top,
                    SWP_NOACTIVATE,
                );
            }
            LRESULT(0)
        }

        WM_RBUTTONUP => {
            let hwnd_tray = OVERLAY_DATA.with(|data| data.borrow().as_ref().map(|d| d.hwnd_tray));
            if let Some(tray_hwnd) = hwnd_tray {
                unsafe {
                    let _ =
                        PostMessageW(Some(tray_hwnd), WM_OVERLAY_RBUTTONUP, WPARAM(0), LPARAM(0));
                }
            }
            LRESULT(0)
        }

        WM_ERASEBKGND => LRESULT(1),

        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = unsafe { BeginPaint(hwnd, &mut ps) };

            if !hdc.0.is_null() {
                paint_overlay(hwnd, hdc);
                unsafe {
                    let _ = EndPaint(hwnd, &ps);
                }
            }
            LRESULT(0)
        }

        WM_DESTROY => {
            OVERLAY_DATA.with(|data| {
                *data.borrow_mut() = None;
            });
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }

        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

#[allow(unsafe_code)]
fn draw_text(
    hdc: windows::Win32::Graphics::Gdi::HDC,
    text: &str,
    rect: &mut RECT,
    flags: windows::Win32::Graphics::Gdi::DRAW_TEXT_FORMAT,
    color: COLORREF,
) {
    unsafe {
        let _ = SetTextColor(hdc, color);
        let mut wide: Vec<u16> = text.encode_utf16().chain(Some(0)).collect();
        let len = wide.len().saturating_sub(1);
        let _ = DrawTextW(hdc, &mut wide[..len], rect, flags);
    }
}

#[allow(unsafe_code)]
fn make_font(pt_size: i32, dpi: u32, weight: i32) -> windows::Win32::Graphics::Gdi::HFONT {
    let height = -(((pt_size * dpi as i32) + 36) / 72);
    let font_name: Vec<u16> = "Segoe UI".encode_utf16().chain(Some(0)).collect();
    unsafe {
        CreateFontW(
            height,
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            FONT_CHARSET(0),
            FONT_OUTPUT_PRECISION(0),
            FONT_CLIP_PRECISION(0),
            CLEARTYPE_QUALITY,
            0,
            PCWSTR(font_name.as_ptr()),
        )
    }
}

// Dark Fluent HUD palette (COLORREF = 0x00BBGGRR)
const BG_CARD: COLORREF = COLORREF(0x001F1612); // #12161F
const BORDER_CARD: COLORREF = COLORREF(0x003D2D25); // #252D3D
const DIVIDER_LINE: COLORREF = COLORREF(0x0033251E); // #1E2533
const BG_WELL: COLORREF = COLORREF(0x0017100C); // #0C1017
const TEXT_PRIMARY: COLORREF = COLORREF(0x00F0E2E2); // #E2E2F0
const TEXT_MUTED: COLORREF = COLORREF(0x00B8A394); // #94A3B8
const DOWN_CYAN: COLORREF = COLORREF(0x00F8BD38); // #38BDF8
const DOWN_TEXT: COLORREF = COLORREF(0x00FFF9F0); // #F0F9FF
const DOWN_FILL: COLORREF = COLORREF(0x00634E16); // #164E63
const UP_AMBER: COLORREF = COLORREF(0x0024BFFB); // #FBBF24
const UP_TEXT: COLORREF = COLORREF(0x00EBFBFF); // #FFFBEB

#[allow(unsafe_code)]
fn paint_overlay(hwnd: HWND, hdc: windows::Win32::Graphics::Gdi::HDC) {
    let mut rect = RECT::default();
    unsafe {
        let _ = GetClientRect(hwnd, &mut rect);
    }
    let width = rect.right - rect.left;
    let height = rect.bottom - rect.top;
    if width <= 0 || height <= 0 {
        return;
    }

    let dpi = get_dpi_for_window(hwnd);

    unsafe {
        let hdc_mem = CreateCompatibleDC(Some(hdc));
        let hbm_mem = CreateCompatibleBitmap(hdc, width, height);
        let old_bm = SelectObject(hdc_mem, hbm_mem.into());

        // 1. Card background + subtle 1px border
        let bg_brush = CreateSolidBrush(BG_CARD);
        let _ = FillRect(hdc_mem, &rect, bg_brush);
        let _ = DeleteObject(bg_brush.into());

        let border_pen = CreatePen(PS_SOLID, 1, BORDER_CARD);
        let null_brush = GetStockObject(NULL_BRUSH);
        let old_pen = SelectObject(hdc_mem, border_pen.into());
        let old_brush = SelectObject(hdc_mem, null_brush);
        let _ = Rectangle(hdc_mem, 0, 0, width, height);
        let _ = SelectObject(hdc_mem, old_brush);
        let _ = SelectObject(hdc_mem, old_pen);
        let _ = DeleteObject(border_pen.into());

        let _ = SetBkMode(hdc_mem, TRANSPARENT);

        OVERLAY_DATA.with(|data| {
            let guard = data.borrow();
            let Some(d) = guard.as_ref() else { return };

            let (speed_unit, is_locked) =
                d.settings.lock().map_or((SpeedUnit::Bytes, false), |ts| {
                    (ts.settings.speed_unit, ts.settings.overlay_locked)
                });

            let (status_tag, dot_color) = match d.snapshot.status {
                MonitorState::Active => match d.snapshot.confidence {
                    MeasurementConfidence::High => ("NAT", COLORREF(0x0099D334)), // #34D399
                    MeasurementConfidence::Medium => ("NAT · MED", UP_AMBER),
                    _ => ("NAT · LOW", TEXT_MUTED),
                },
                MonitorState::UnsupportedNetworkingMode => ("UNSUPPORTED", COLORREF(0x007171F8)), // #F87171
                MonitorState::Disconnected => ("OFFLINE", COLORREF(0x008B7464)), // #64748B
            };

            let pad_x = scale_px(10, dpi);
            let top_pad = scale_px(6, dpi);
            let header_h = scale_px(18, dpi);
            let row_h = scale_px(19, dpi);

            // 2. Header strip: status dot + "WSL2" + right-aligned tag
            let dot_size = scale_px(7, dpi).max(5);
            let dot_y = top_pad + (header_h - dot_size) / 2;
            let dot_brush = CreateSolidBrush(dot_color);
            let null_pen = GetStockObject(NULL_PEN);
            let prev_pen = SelectObject(hdc_mem, null_pen);
            let prev_brush = SelectObject(hdc_mem, dot_brush.into());
            let _ = Ellipse(hdc_mem, pad_x, dot_y, pad_x + dot_size, dot_y + dot_size);
            let _ = SelectObject(hdc_mem, prev_brush);
            let _ = SelectObject(hdc_mem, prev_pen);
            let _ = DeleteObject(dot_brush.into());

            let hfont_title = make_font(8, dpi, FW_BOLD.0 as i32);
            let hfont_tag = make_font(8, dpi, FW_SEMIBOLD.0 as i32);
            let hfont_label = make_font(8, dpi, FW_SEMIBOLD.0 as i32);
            let hfont_speed = make_font(10, dpi, FW_BOLD.0 as i32);
            let hfont_note = make_font(7, dpi, FW_SEMIBOLD.0 as i32);

            let old_font = SelectObject(hdc_mem, hfont_title.into());
            let mut title_rect = RECT {
                left: pad_x + dot_size + scale_px(6, dpi),
                top: top_pad,
                right: width / 2,
                bottom: top_pad + header_h,
            };
            draw_text(
                hdc_mem,
                "WSL2",
                &mut title_rect,
                DT_LEFT | DT_SINGLELINE | DT_VCENTER,
                TEXT_PRIMARY,
            );

            let tag_text = if is_locked {
                format!("{status_tag} · LOCKED")
            } else {
                status_tag.to_string()
            };
            let _ = SelectObject(hdc_mem, hfont_tag.into());
            let mut tag_rect = RECT {
                left: width / 3,
                top: top_pad,
                right: width - pad_x,
                bottom: top_pad + header_h,
            };
            let tag_color = if d.snapshot.status == MonitorState::UnsupportedNetworkingMode {
                dot_color
            } else {
                TEXT_MUTED
            };
            draw_text(
                hdc_mem,
                &tag_text,
                &mut tag_rect,
                DT_RIGHT | DT_SINGLELINE | DT_VCENTER,
                tag_color,
            );

            // Subtle header divider
            let div_y = top_pad + header_h + scale_px(2, dpi);
            let div_pen = CreatePen(PS_SOLID, 1, DIVIDER_LINE);
            let prev_pen2 = SelectObject(hdc_mem, div_pen.into());
            let _ = MoveToEx(hdc_mem, pad_x, div_y, None);
            let _ = LineTo(hdc_mem, width - pad_x, div_y);
            let _ = SelectObject(hdc_mem, prev_pen2);
            let _ = DeleteObject(div_pen.into());

            // 3. Speed rows (Download & Upload)
            let rows_top = div_y + scale_px(3, dpi);
            let label_right = pad_x + scale_px(64, dpi);

            let _ = SelectObject(hdc_mem, hfont_label.into());
            let mut down_lbl_rect = RECT {
                left: pad_x,
                top: rows_top,
                right: label_right,
                bottom: rows_top + row_h,
            };
            draw_text(
                hdc_mem,
                "↓  DOWN",
                &mut down_lbl_rect,
                DT_LEFT | DT_SINGLELINE | DT_VCENTER,
                DOWN_CYAN,
            );

            let mut up_lbl_rect = RECT {
                left: pad_x,
                top: rows_top + row_h,
                right: label_right,
                bottom: rows_top + row_h * 2,
            };
            draw_text(
                hdc_mem,
                "↑  UP",
                &mut up_lbl_rect,
                DT_LEFT | DT_SINGLELINE | DT_VCENTER,
                UP_AMBER,
            );

            let _ = SelectObject(hdc_mem, hfont_speed.into());
            let down_val = format_speed(d.snapshot.download_speed, speed_unit);
            let up_val = format_speed(d.snapshot.upload_speed, speed_unit);

            let mut down_val_rect = RECT {
                left: label_right,
                top: rows_top,
                right: width - pad_x,
                bottom: rows_top + row_h,
            };
            draw_text(
                hdc_mem,
                &down_val,
                &mut down_val_rect,
                DT_RIGHT | DT_SINGLELINE | DT_VCENTER,
                DOWN_TEXT,
            );

            let mut up_val_rect = RECT {
                left: label_right,
                top: rows_top + row_h,
                right: width - pad_x,
                bottom: rows_top + row_h * 2,
            };
            draw_text(
                hdc_mem,
                &up_val,
                &mut up_val_rect,
                DT_RIGHT | DT_SINGLELINE | DT_VCENTER,
                UP_TEXT,
            );

            // 4. Mini sparkline well at bottom
            let well_top = rows_top + row_h * 2 + scale_px(4, dpi);
            let well_bottom = height - scale_px(7, dpi);
            let well_rect = RECT {
                left: pad_x,
                top: well_top,
                right: width - pad_x,
                bottom: well_bottom,
            };

            if well_rect.bottom - well_rect.top >= 10 && well_rect.right - well_rect.left >= 20 {
                let well_brush = CreateSolidBrush(BG_WELL);
                let _ = FillRect(hdc_mem, &well_rect, well_brush);
                let _ = DeleteObject(well_brush.into());

                let well_pen = CreatePen(PS_SOLID, 1, DIVIDER_LINE);
                let null_b2 = GetStockObject(NULL_BRUSH);
                let p_pen = SelectObject(hdc_mem, well_pen.into());
                let p_brush = SelectObject(hdc_mem, null_b2);
                let _ = Rectangle(
                    hdc_mem,
                    well_rect.left,
                    well_rect.top,
                    well_rect.right,
                    well_rect.bottom,
                );
                let _ = SelectObject(hdc_mem, p_brush);
                let _ = SelectObject(hdc_mem, p_pen);
                let _ = DeleteObject(well_pen.into());

                if d.snapshot.status == MonitorState::UnsupportedNetworkingMode {
                    let _ = SelectObject(hdc_mem, hfont_note.into());
                    let mut note_rect = well_rect;
                    draw_text(
                        hdc_mem,
                        "NAT mode required (.wslconfig)",
                        &mut note_rect,
                        DT_CENTER | DT_SINGLELINE | DT_VCENTER,
                        TEXT_MUTED,
                    );
                } else {
                    let inner_left = well_rect.left + 2;
                    let inner_right = well_rect.right - 2;
                    let inner_bottom = well_rect.bottom - 2;
                    let inner_h = (inner_bottom - (well_rect.top + 2)).max(1);
                    let inner_w = (inner_right - inner_left).max(1);

                    let (down_h, up_h, count) = d.sparkline.normalized_heights(inner_h);
                    if count > 0 {
                        let start_slot = SPARKLINE_CAPACITY - count;
                        let denom = (SPARKLINE_CAPACITY - 1) as i32;
                        let mut down_pts = Vec::with_capacity(count);
                        let mut up_pts = Vec::with_capacity(count);

                        let fill_pen = CreatePen(PS_SOLID, 2, DOWN_FILL);
                        let prev_fill_pen = SelectObject(hdc_mem, fill_pen.into());

                        for i in 0..count {
                            let slot = (start_slot + i) as i32;
                            let x = inner_left + (slot * inner_w) / denom;
                            let dy = inner_bottom - down_h[i];
                            let uy = inner_bottom - up_h[i];

                            if down_h[i] > 0 {
                                let _ = MoveToEx(hdc_mem, x, inner_bottom, None);
                                let _ = LineTo(hdc_mem, x, dy);
                            }

                            down_pts.push(POINT { x, y: dy });
                            up_pts.push(POINT { x, y: uy });
                        }

                        let _ = SelectObject(hdc_mem, prev_fill_pen);
                        let _ = DeleteObject(fill_pen.into());

                        if count >= 2 {
                            let down_pen = CreatePen(PS_SOLID, 1, DOWN_CYAN);
                            let p1 = SelectObject(hdc_mem, down_pen.into());
                            let _ = Polyline(hdc_mem, &down_pts);
                            let _ = SelectObject(hdc_mem, p1);
                            let _ = DeleteObject(down_pen.into());

                            let up_pen = CreatePen(PS_SOLID, 1, UP_AMBER);
                            let p2 = SelectObject(hdc_mem, up_pen.into());
                            let _ = Polyline(hdc_mem, &up_pts);
                            let _ = SelectObject(hdc_mem, p2);
                            let _ = DeleteObject(up_pen.into());
                        }
                    }
                }
            }

            let _ = SelectObject(hdc_mem, old_font);
            let _ = DeleteObject(hfont_title.into());
            let _ = DeleteObject(hfont_tag.into());
            let _ = DeleteObject(hfont_label.into());
            let _ = DeleteObject(hfont_speed.into());
            let _ = DeleteObject(hfont_note.into());
        });

        let _ = windows::Win32::Graphics::Gdi::BitBlt(
            hdc,
            0,
            0,
            width,
            height,
            Some(hdc_mem),
            0,
            0,
            SRCCOPY,
        );

        let _ = SelectObject(hdc_mem, old_bm);
        let _ = DeleteObject(hbm_mem.into());
        let _ = DeleteDC(hdc_mem);
    }
}
