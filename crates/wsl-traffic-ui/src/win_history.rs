//! Native dark-mode Usage History window for Windows.
#![cfg(windows)]
#![allow(non_snake_case)]
#![allow(
    clippy::borrow_as_ptr,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_precision_loss,
    clippy::too_many_lines,
    clippy::unreadable_literal
)]

use std::cell::{Cell, RefCell};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
    DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CLEARTYPE_QUALITY, CreateCompatibleBitmap, CreateCompatibleDC, CreateFontW,
    CreatePen, CreateSolidBrush, DT_CENTER, DT_LEFT, DT_RIGHT, DT_SINGLELINE, DT_VCENTER, DeleteDC,
    DeleteObject, DrawTextW, EndPaint, FONT_CHARSET, FONT_CLIP_PRECISION, FONT_OUTPUT_PRECISION,
    FW_BOLD, FW_NORMAL, FW_SEMIBOLD, FillRect, InvalidateRect, LineTo, MoveToEx, PAINTSTRUCT,
    PS_SOLID, RoundRect, SRCCOPY, SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE;
use windows::Win32::UI::WindowsAndMessaging::{
    CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect,
    GetSystemMetrics, IDC_ARROW, IDC_HAND, IsWindow, LoadCursorW, RegisterClassW, SM_CXSCREEN,
    SM_CYSCREEN, SPI_GETWORKAREA, SW_RESTORE, SW_SHOW, SWP_NOACTIVATE, SetCursor,
    SetForegroundWindow, SetWindowPos, ShowWindow, SystemParametersInfoW, WINDOW_EX_STYLE,
    WM_DESTROY, WM_DPICHANGED, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_PAINT,
    WNDCLASSW, WS_CAPTION, WS_MINIMIZEBOX, WS_OVERLAPPED, WS_SYSMENU,
};
use windows::core::{PCWSTR, w};

use crate::chart_math::{format_bytes_human, format_history_key, summarize_history};
use crate::win_tray::load_app_icon;

const BASE_HISTORY_WIDTH: i32 = 500;
const BASE_HISTORY_HEIGHT: i32 = 460;

#[derive(Clone, Copy, PartialEq, Eq)]
enum HistoryTab {
    Daily,
    Hourly,
}

type HistoryRows = Vec<(String, u64, u64)>;

struct HistoryViewState {
    active_tab: HistoryTab,
    daily_rows: HistoryRows,
    hourly_rows: HistoryRows,
    daily_tab_rect: RECT,
    hourly_tab_rect: RECT,
    refresh_btn_rect: RECT,
}

const BG_CANVAS: COLORREF = COLORREF(0x001C130F); // #0F131C
const BG_CARD: COLORREF = COLORREF(0x00291C16); // #161C29
const BG_PILL_ACTIVE: COLORREF = COLORREF(0x00463222); // #223246
const BG_TRACK: COLORREF = COLORREF(0x001F1711); // #11171F
const BORDER_SUBTLE: COLORREF = COLORREF(0x003D2D25); // #252D3D
const BORDER_ACCENT: COLORREF = COLORREF(0x00B87A38); // #387AB8
const TEXT_PRIMARY: COLORREF = COLORREF(0x00F0E2E2); // #E2E2F0
const TEXT_MUTED: COLORREF = COLORREF(0x00B8A394); // #94A3B8
const DOWN_CYAN: COLORREF = COLORREF(0x00F8BD38); // #38BDF8
const UP_AMBER: COLORREF = COLORREF(0x0024BFFB); // #FBBF24

thread_local! {
    static HISTORY_HWND: Cell<Option<HWND>> = const { Cell::new(None) };
    static HISTORY_STATE: RefCell<Option<HistoryViewState>> = const { RefCell::new(None) };
}

const fn scale_px(px: i32, dpi: u32) -> i32 {
    ((px * dpi as i32) + 48) / 96
}

const fn rect_contains(rect: &RECT, x: i32, y: i32) -> bool {
    x >= rect.left && x < rect.right && y >= rect.top && y < rect.bottom
}

fn decode_mouse_pos(lparam: LPARAM) -> (i32, i32) {
    let x = i32::from((lparam.0 & 0xFFFF) as i16);
    let y = i32::from(((lparam.0 >> 16) & 0xFFFF) as i16);
    (x, y)
}

fn load_history_rows() -> (HistoryRows, HistoryRows) {
    let _ = wsl_traffic_storage::flush_history();
    let daily = wsl_traffic_storage::get_recent_daily_history(7).unwrap_or_default();
    let hourly = wsl_traffic_storage::get_recent_hourly_history(24).unwrap_or_default();
    (daily, hourly)
}

/// Open or focus the native dark-mode Usage History window.
#[allow(unsafe_code)]
pub fn open_history_window(_owner_hwnd: HWND) {
    let (daily_rows, hourly_rows) = load_history_rows();

    if let Some(existing) = HISTORY_HWND.with(Cell::get) {
        if unsafe { IsWindow(Some(existing)) }.as_bool() {
            HISTORY_STATE.with(|state| {
                if let Some(s) = state.borrow_mut().as_mut() {
                    s.daily_rows = daily_rows;
                    s.hourly_rows = hourly_rows;
                }
            });
            unsafe {
                let _ = InvalidateRect(Some(existing), None, false);
                let _ = ShowWindow(existing, SW_RESTORE);
                let _ = SetForegroundWindow(existing);
            }
            return;
        }
        HISTORY_HWND.with(|h| h.set(None));
    }

    let Ok(instance) = (unsafe { GetModuleHandleW(None) }) else {
        return;
    };

    let class_name = w!("WSLTrafficHistoryClass");
    let wnd_class = WNDCLASSW {
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(WndProcHistory),
        hInstance: instance.into(),
        lpszClassName: class_name,
        hIcon: load_app_icon(instance.into()),
        ..Default::default()
    };

    unsafe {
        RegisterClassW(&wnd_class);
    }

    let dpi = unsafe {
        let d = windows::Win32::UI::HiDpi::GetDpiForSystem();
        if d == 0 { 96 } else { d }
    };
    let win_w = scale_px(BASE_HISTORY_WIDTH, dpi);
    let win_h = scale_px(BASE_HISTORY_HEIGHT, dpi);

    let work_area = unsafe {
        let mut r = RECT::default();
        if SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some(std::ptr::from_mut(&mut r).cast()),
            windows::Win32::UI::WindowsAndMessaging::SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
        .is_ok()
        {
            r
        } else {
            RECT {
                left: 0,
                top: 0,
                right: GetSystemMetrics(SM_CXSCREEN),
                bottom: GetSystemMetrics(SM_CYSCREEN),
            }
        }
    };

    let x = work_area.left + ((work_area.right - work_area.left) - win_w) / 2;
    let y = work_area.top + ((work_area.bottom - work_area.top) - win_h) / 2;

    HISTORY_STATE.with(|state| {
        *state.borrow_mut() = Some(HistoryViewState {
            active_tab: HistoryTab::Daily,
            daily_rows,
            hourly_rows,
            daily_tab_rect: RECT::default(),
            hourly_tab_rect: RECT::default(),
            refresh_btn_rect: RECT::default(),
        });
    });

    let Ok(hwnd) = (unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class_name,
            w!("WSL2 Usage History"),
            WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX,
            x,
            y,
            win_w,
            win_h,
            None,
            None,
            Some(windows::Win32::Foundation::HINSTANCE(instance.0)),
            None,
        )
    }) else {
        HISTORY_STATE.with(|state| *state.borrow_mut() = None);
        return;
    };

    unsafe {
        let dark: i32 = 1;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            std::ptr::from_ref(&dark).cast(),
            u32::try_from(std::mem::size_of_val(&dark)).unwrap_or(4),
        );
        let corner = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            std::ptr::from_ref(&corner).cast(),
            u32::try_from(std::mem::size_of_val(&corner)).unwrap_or(4),
        );
    }

    HISTORY_HWND.with(|h| h.set(Some(hwnd)));

    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
    }
}

/// Close the Usage History window if it is currently open.
#[allow(unsafe_code)]
pub fn close_history_window() {
    if let Some(hwnd) = HISTORY_HWND.with(|h| h.replace(None)) {
        if unsafe { IsWindow(Some(hwnd)) }.as_bool() {
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
        }
    }
}

#[allow(unsafe_code)]
unsafe extern "system" fn WndProcHistory(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_MOUSEMOVE => {
            let (x, y) = decode_mouse_pos(lparam);
            let over_interactive = HISTORY_STATE.with(|state| {
                state.borrow().as_ref().is_some_and(|s| {
                    rect_contains(&s.daily_tab_rect, x, y)
                        || rect_contains(&s.hourly_tab_rect, x, y)
                        || rect_contains(&s.refresh_btn_rect, x, y)
                })
            });
            let cursor = if over_interactive {
                IDC_HAND
            } else {
                IDC_ARROW
            };
            unsafe {
                if let Ok(hcur) = LoadCursorW(None, cursor) {
                    let _ = SetCursor(Some(hcur));
                }
            }
            LRESULT(0)
        }

        WM_LBUTTONUP => {
            let (x, y) = decode_mouse_pos(lparam);
            let mut action = 0u8; // 1 = daily, 2 = hourly, 3 = refresh
            HISTORY_STATE.with(|state| {
                if let Some(s) = state.borrow().as_ref() {
                    if rect_contains(&s.daily_tab_rect, x, y) {
                        action = 1;
                    } else if rect_contains(&s.hourly_tab_rect, x, y) {
                        action = 2;
                    } else if rect_contains(&s.refresh_btn_rect, x, y) {
                        action = 3;
                    }
                }
            });

            if action == 1 || action == 2 {
                HISTORY_STATE.with(|state| {
                    if let Some(s) = state.borrow_mut().as_mut() {
                        s.active_tab = if action == 1 {
                            HistoryTab::Daily
                        } else {
                            HistoryTab::Hourly
                        };
                    }
                });
                unsafe {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            } else if action == 3 {
                let (daily_rows, hourly_rows) = load_history_rows();
                HISTORY_STATE.with(|state| {
                    if let Some(s) = state.borrow_mut().as_mut() {
                        s.daily_rows = daily_rows;
                        s.hourly_rows = hourly_rows;
                    }
                });
                unsafe {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            }
            LRESULT(0)
        }

        WM_KEYDOWN => {
            if wparam.0 as u16 == VK_ESCAPE.0 {
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
                return LRESULT(0);
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }

        WM_DPICHANGED => {
            let suggested_rect = unsafe { *(lparam.0 as *const RECT) };
            unsafe {
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    suggested_rect.left,
                    suggested_rect.top,
                    suggested_rect.right - suggested_rect.left,
                    suggested_rect.bottom - suggested_rect.top,
                    SWP_NOACTIVATE,
                );
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            LRESULT(0)
        }

        WM_ERASEBKGND => LRESULT(1),

        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
            if !hdc.0.is_null() {
                paint_history(hwnd, hdc);
                unsafe {
                    let _ = EndPaint(hwnd, &ps);
                }
            }
            LRESULT(0)
        }

        WM_DESTROY => {
            HISTORY_HWND.with(|h| h.set(None));
            HISTORY_STATE.with(|state| *state.borrow_mut() = None);
            LRESULT(0)
        }

        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

#[allow(unsafe_code)]
fn draw_round_box(
    hdc: windows::Win32::Graphics::Gdi::HDC,
    rect: &RECT,
    radius: i32,
    fill: COLORREF,
    border: COLORREF,
) {
    unsafe {
        let brush = CreateSolidBrush(fill);
        let pen = CreatePen(PS_SOLID, 1, border);
        let old_b = SelectObject(hdc, brush.into());
        let old_p = SelectObject(hdc, pen.into());
        let _ = RoundRect(
            hdc,
            rect.left,
            rect.top,
            rect.right,
            rect.bottom,
            radius,
            radius,
        );
        let _ = SelectObject(hdc, old_b);
        let _ = SelectObject(hdc, old_p);
        let _ = DeleteObject(brush.into());
        let _ = DeleteObject(pen.into());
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

#[allow(unsafe_code)]
fn paint_history(hwnd: HWND, hdc: windows::Win32::Graphics::Gdi::HDC) {
    let mut rect = RECT::default();
    unsafe {
        let _ = GetClientRect(hwnd, &mut rect);
    }
    let width = rect.right - rect.left;
    let height = rect.bottom - rect.top;
    if width <= 0 || height <= 0 {
        return;
    }

    let dpi = unsafe {
        let d = windows::Win32::UI::HiDpi::GetDpiForWindow(hwnd);
        if d == 0 { 96 } else { d }
    };

    unsafe {
        let hdc_mem = CreateCompatibleDC(Some(hdc));
        let hbm_mem = CreateCompatibleBitmap(hdc, width, height);
        let old_bm = SelectObject(hdc_mem, hbm_mem.into());

        let bg_brush = CreateSolidBrush(BG_CANVAS);
        let _ = FillRect(hdc_mem, &rect, bg_brush);
        let _ = DeleteObject(bg_brush.into());
        let _ = SetBkMode(hdc_mem, TRANSPARENT);

        let hfont_title = make_font(12, dpi, FW_BOLD.0 as i32);
        let hfont_pill = make_font(9, dpi, FW_SEMIBOLD.0 as i32);
        let hfont_label = make_font(8, dpi, FW_SEMIBOLD.0 as i32);
        let hfont_value = make_font(9, dpi, FW_BOLD.0 as i32);
        let hfont_row = make_font(9, dpi, FW_NORMAL.0 as i32);

        let old_font = SelectObject(hdc_mem, hfont_title.into());

        HISTORY_STATE.with(|state| {
            let mut guard = state.borrow_mut();
            let Some(s) = guard.as_mut() else { return };

            let pad = scale_px(16, dpi);
            let pill_h = scale_px(26, dpi);
            let pill_r = scale_px(8, dpi);

            // 1. Header bar: Title + Tabs + Refresh
            let header_top = scale_px(14, dpi);
            let mut title_rect = RECT {
                left: pad,
                top: header_top,
                right: width / 2,
                bottom: header_top + scale_px(24, dpi),
            };
            draw_text(
                hdc_mem,
                "WSL2 Usage History",
                &mut title_rect,
                DT_LEFT | DT_SINGLELINE | DT_VCENTER,
                TEXT_PRIMARY,
            );

            let tabs_top = header_top + scale_px(30, dpi);
            let daily_w = scale_px(84, dpi);
            let hourly_w = scale_px(94, dpi);
            let refresh_w = scale_px(76, dpi);
            let gap = scale_px(8, dpi);

            s.daily_tab_rect = RECT {
                left: pad,
                top: tabs_top,
                right: pad + daily_w,
                bottom: tabs_top + pill_h,
            };
            s.hourly_tab_rect = RECT {
                left: pad + daily_w + gap,
                top: tabs_top,
                right: pad + daily_w + gap + hourly_w,
                bottom: tabs_top + pill_h,
            };
            s.refresh_btn_rect = RECT {
                left: width - pad - refresh_w,
                top: tabs_top,
                right: width - pad,
                bottom: tabs_top + pill_h,
            };

            let _ = SelectObject(hdc_mem, hfont_pill.into());
            let (d_fill, d_border, d_txt) = if s.active_tab == HistoryTab::Daily {
                (BG_PILL_ACTIVE, BORDER_ACCENT, TEXT_PRIMARY)
            } else {
                (BG_CARD, BORDER_SUBTLE, TEXT_MUTED)
            };
            draw_round_box(hdc_mem, &s.daily_tab_rect, pill_r, d_fill, d_border);
            let mut dt_rect = s.daily_tab_rect;
            draw_text(
                hdc_mem,
                "Daily (7d)",
                &mut dt_rect,
                DT_CENTER | DT_SINGLELINE | DT_VCENTER,
                d_txt,
            );

            let (h_fill, h_border, h_txt) = if s.active_tab == HistoryTab::Hourly {
                (BG_PILL_ACTIVE, BORDER_ACCENT, TEXT_PRIMARY)
            } else {
                (BG_CARD, BORDER_SUBTLE, TEXT_MUTED)
            };
            draw_round_box(hdc_mem, &s.hourly_tab_rect, pill_r, h_fill, h_border);
            let mut ht_rect = s.hourly_tab_rect;
            draw_text(
                hdc_mem,
                "Hourly (24h)",
                &mut ht_rect,
                DT_CENTER | DT_SINGLELINE | DT_VCENTER,
                h_txt,
            );

            draw_round_box(hdc_mem, &s.refresh_btn_rect, pill_r, BG_CARD, BORDER_SUBTLE);
            let mut ref_rect = s.refresh_btn_rect;
            draw_text(
                hdc_mem,
                "Refresh",
                &mut ref_rect,
                DT_CENTER | DT_SINGLELINE | DT_VCENTER,
                TEXT_PRIMARY,
            );

            // 2. Summary cards (3 columns)
            let (rows, today_key, first_title, second_title) = match s.active_tab {
                HistoryTab::Daily => (
                    &s.daily_rows,
                    wsl_traffic_storage::current_daily_key(),
                    "TODAY (UTC)",
                    "7-DAY TOTAL",
                ),
                HistoryTab::Hourly => (
                    &s.hourly_rows,
                    wsl_traffic_storage::current_hourly_key(),
                    "THIS HOUR (UTC)",
                    "24H TOTAL",
                ),
            };

            let summary = summarize_history(rows, &today_key);
            let cards_top = tabs_top + pill_h + scale_px(12, dpi);
            let card_h = scale_px(64, dpi);
            let card_gap = scale_px(10, dpi);
            let card_w = ((width - pad * 2) - card_gap * 2) / 3;
            let card_r = scale_px(8, dpi);

            let card_specs = [
                (
                    first_title,
                    format!("↓ {}", format_bytes_human(summary.today_down)),
                    format!("↑ {}", format_bytes_human(summary.today_up)),
                    DOWN_CYAN,
                    UP_AMBER,
                ),
                (
                    second_title,
                    format!("↓ {}", format_bytes_human(summary.period_down)),
                    format!("↑ {}", format_bytes_human(summary.period_up)),
                    DOWN_CYAN,
                    UP_AMBER,
                ),
                (
                    "PEAK BUCKET",
                    format_bytes_human(summary.peak_total),
                    summary.peak_label.clone(),
                    TEXT_PRIMARY,
                    TEXT_MUTED,
                ),
            ];

            for (idx, (hdr, line1, line2, c1, c2)) in card_specs.iter().enumerate() {
                let left = pad + (idx as i32) * (card_w + card_gap);
                let c_rect = RECT {
                    left,
                    top: cards_top,
                    right: left + card_w,
                    bottom: cards_top + card_h,
                };
                draw_round_box(hdc_mem, &c_rect, card_r, BG_CARD, BORDER_SUBTLE);

                let inner_pad = scale_px(10, dpi);
                let _ = SelectObject(hdc_mem, hfont_label.into());
                let mut hdr_rect = RECT {
                    left: c_rect.left + inner_pad,
                    top: c_rect.top + scale_px(6, dpi),
                    right: c_rect.right - inner_pad,
                    bottom: c_rect.top + scale_px(22, dpi),
                };
                draw_text(
                    hdc_mem,
                    hdr,
                    &mut hdr_rect,
                    DT_LEFT | DT_SINGLELINE | DT_VCENTER,
                    TEXT_MUTED,
                );

                let _ = SelectObject(hdc_mem, hfont_value.into());
                let mut l1_rect = RECT {
                    left: c_rect.left + inner_pad,
                    top: c_rect.top + scale_px(22, dpi),
                    right: c_rect.right - inner_pad,
                    bottom: c_rect.top + scale_px(40, dpi),
                };
                draw_text(
                    hdc_mem,
                    line1,
                    &mut l1_rect,
                    DT_LEFT | DT_SINGLELINE | DT_VCENTER,
                    *c1,
                );

                let _ = SelectObject(hdc_mem, hfont_row.into());
                let mut l2_rect = RECT {
                    left: c_rect.left + inner_pad,
                    top: c_rect.top + scale_px(40, dpi),
                    right: c_rect.right - inner_pad,
                    bottom: c_rect.top + scale_px(58, dpi),
                };
                draw_text(
                    hdc_mem,
                    line2,
                    &mut l2_rect,
                    DT_LEFT | DT_SINGLELINE | DT_VCENTER,
                    *c2,
                );
            }

            // 3. Breakdown panel
            let list_top = cards_top + card_h + scale_px(12, dpi);
            let list_rect = RECT {
                left: pad,
                top: list_top,
                right: width - pad,
                bottom: height - scale_px(14, dpi),
            };
            draw_round_box(hdc_mem, &list_rect, card_r, BG_CARD, BORDER_SUBTLE);

            let max_rows = match s.active_tab {
                HistoryTab::Daily => 7usize,
                HistoryTab::Hourly => 12usize,
            };

            let section_title = match s.active_tab {
                HistoryTab::Daily => "DAILY BREAKDOWN (LAST 7 DAYS)".to_string(),
                HistoryTab::Hourly => {
                    if rows.len() <= max_rows {
                        "HOURLY BREAKDOWN (LAST 24H)".to_string()
                    } else {
                        format!(
                            "HOURLY BREAKDOWN (LAST 24H · LATEST {max_rows} OF {} ACTIVE HOURS)",
                            rows.len()
                        )
                    }
                }
            };

            let row_pad = scale_px(12, dpi);
            let _ = SelectObject(hdc_mem, hfont_label.into());
            let mut section_rect = RECT {
                left: list_rect.left + row_pad,
                top: list_rect.top + scale_px(8, dpi),
                right: list_rect.right - row_pad,
                bottom: list_rect.top + scale_px(24, dpi),
            };
            draw_text(
                hdc_mem,
                &section_title,
                &mut section_rect,
                DT_LEFT | DT_SINGLELINE | DT_VCENTER,
                TEXT_MUTED,
            );

            let display_rows: Vec<&(String, u64, u64)> = rows.iter().rev().take(max_rows).collect();

            if display_rows.is_empty() {
                let _ = SelectObject(hdc_mem, hfont_row.into());
                let mut empty_rect = RECT {
                    left: list_rect.left,
                    top: list_rect.top + scale_px(24, dpi),
                    right: list_rect.right,
                    bottom: list_rect.bottom,
                };
                draw_text(
                    hdc_mem,
                    "No recorded WSL traffic in this window yet.",
                    &mut empty_rect,
                    DT_CENTER | DT_SINGLELINE | DT_VCENTER,
                    TEXT_MUTED,
                );
            } else {
                let max_row_total = display_rows
                    .iter()
                    .map(|(_, up, down)| up.saturating_add(*down))
                    .max()
                    .unwrap_or(1)
                    .max(1);

                let inner_top = list_rect.top + scale_px(28, dpi);
                let inner_bottom = list_rect.bottom - scale_px(10, dpi);
                let avail_h = (inner_bottom - inner_top).max(1);
                let row_slot = (avail_h / (display_rows.len() as i32)).clamp(18, scale_px(28, dpi));

                let label_w = scale_px(86, dpi);
                let totals_w = scale_px(166, dpi);
                let bar_left = list_rect.left + row_pad + label_w + scale_px(8, dpi);
                let bar_right = list_rect.right - row_pad - totals_w - scale_px(10, dpi);
                let bar_h = scale_px(8, dpi).max(4);
                let bar_w = (bar_right - bar_left).max(12);

                let _ = SelectObject(hdc_mem, hfont_row.into());

                for (idx, (key, up, down)) in display_rows.iter().enumerate() {
                    let y0 = inner_top + (idx as i32) * row_slot;
                    let y1 = y0 + row_slot;

                    if idx > 0 {
                        let sep_pen = CreatePen(PS_SOLID, 1, BG_TRACK);
                        let p = SelectObject(hdc_mem, sep_pen.into());
                        let _ = MoveToEx(hdc_mem, list_rect.left + row_pad, y0, None);
                        let _ = LineTo(hdc_mem, list_rect.right - row_pad, y0);
                        let _ = SelectObject(hdc_mem, p);
                        let _ = DeleteObject(sep_pen.into());
                    }

                    let mut key_rect = RECT {
                        left: list_rect.left + row_pad,
                        top: y0,
                        right: list_rect.left + row_pad + label_w,
                        bottom: y1,
                    };
                    draw_text(
                        hdc_mem,
                        &format_history_key(key),
                        &mut key_rect,
                        DT_LEFT | DT_SINGLELINE | DT_VCENTER,
                        TEXT_PRIMARY,
                    );

                    // Track bar
                    let bar_y = y0 + (row_slot - bar_h) / 2;
                    let track_rect = RECT {
                        left: bar_left,
                        top: bar_y,
                        right: bar_left + bar_w,
                        bottom: bar_y + bar_h,
                    };
                    let track_brush = CreateSolidBrush(BG_TRACK);
                    let _ = FillRect(hdc_mem, &track_rect, track_brush);
                    let _ = DeleteObject(track_brush.into());

                    let row_total = up.saturating_add(*down);
                    if row_total > 0 {
                        let total_px = ((row_total as f64 / max_row_total as f64)
                            * f64::from(bar_w))
                        .round()
                        .clamp(2.0, f64::from(bar_w)) as i32;
                        let down_px = (((*down as f64 / row_total as f64) * f64::from(total_px))
                            .round() as i32)
                            .clamp(0, total_px);
                        let up_px = total_px - down_px;

                        if down_px > 0 {
                            let down_bar_rect = RECT {
                                left: bar_left,
                                top: bar_y,
                                right: bar_left + down_px,
                                bottom: bar_y + bar_h,
                            };
                            let down_brush = CreateSolidBrush(DOWN_CYAN);
                            let _ = FillRect(hdc_mem, &down_bar_rect, down_brush);
                            let _ = DeleteObject(down_brush.into());
                        }
                        if up_px > 0 {
                            let up_bar_rect = RECT {
                                left: bar_left + down_px,
                                top: bar_y,
                                right: bar_left + down_px + up_px,
                                bottom: bar_y + bar_h,
                            };
                            let up_brush = CreateSolidBrush(UP_AMBER);
                            let _ = FillRect(hdc_mem, &up_bar_rect, up_brush);
                            let _ = DeleteObject(up_brush.into());
                        }
                    }

                    let totals_text = format!(
                        "↓ {}  ↑ {}",
                        format_bytes_human(*down),
                        format_bytes_human(*up)
                    );
                    let mut tot_rect = RECT {
                        left: list_rect.right - row_pad - totals_w,
                        top: y0,
                        right: list_rect.right - row_pad,
                        bottom: y1,
                    };
                    draw_text(
                        hdc_mem,
                        &totals_text,
                        &mut tot_rect,
                        DT_RIGHT | DT_SINGLELINE | DT_VCENTER,
                        TEXT_MUTED,
                    );
                }
            }
        });

        let _ = SelectObject(hdc_mem, old_font);
        let _ = DeleteObject(hfont_title.into());
        let _ = DeleteObject(hfont_pill.into());
        let _ = DeleteObject(hfont_label.into());
        let _ = DeleteObject(hfont_value.into());
        let _ = DeleteObject(hfont_row.into());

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
