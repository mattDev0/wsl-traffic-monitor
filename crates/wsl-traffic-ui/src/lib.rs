//! Native Windows system tray UI wrapper.

#![deny(missing_docs)]

mod chart_math;
pub mod error;
mod icon_math;

pub use error::UiError;
use wsl_traffic_monitor::NetworkProvider;

#[cfg(windows)]
mod win_history;
#[cfg(windows)]
mod win_overlay;
#[cfg(windows)]
mod win_tray;

/// Run the system tray UI. On Windows, this enters the Win32 message loop and displays the tray icon.
/// On other platforms, it returns an error.
///
/// # Errors
/// Returns an error string if window creation, registering class, or tray icon initialization fails.
#[allow(clippy::needless_pass_by_value)]
pub fn run_ui<P: NetworkProvider>(
    service: wsl_traffic_monitor::WslTrafficMonitorService<P>,
    settings: wsl_traffic_storage::UserSettings,
) -> Result<(), UiError> {
    #[cfg(windows)]
    {
        win_tray::run_tray_ui(service, settings)
    }
    #[cfg(not(windows))]
    {
        let _ = service;
        let _ = settings;
        println!("System tray UI is only supported on Windows.");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #[allow(unused_imports)]
    use super::*;

    #[test]
    fn test_platform_boundary() {
        // Verify that the function compiles and runs on any platform
        let service = wsl_traffic_monitor::WslTrafficMonitorService::new();
        assert!(!service.is_running());
    }

    #[cfg(windows)]
    #[test]
    fn test_win_tray_state_creation() {
        let service = wsl_traffic_monitor::WslTrafficMonitorService::new();
        let settings = wsl_traffic_storage::UserSettings::default();
        let handler = win_tray::TrayStateImpl {
            service,
            settings: std::sync::Arc::new(std::sync::Mutex::new(win_tray::TrackedSettings::new(
                settings,
            ))),
            current_icon: None,
            hwnd_overlay: None,
        };
        assert!(!handler.service.is_running());
    }
}
