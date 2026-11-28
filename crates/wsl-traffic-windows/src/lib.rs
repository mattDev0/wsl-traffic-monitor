//! Windows platform boundary.
#![allow(
    clippy::borrow_as_ptr,
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_ptr_alignment,
    clippy::cast_sign_loss,
    clippy::doc_markdown,
    clippy::field_reassign_with_default,
    clippy::items_after_statements,
    clippy::manual_string_new,
    clippy::ptr_as_ptr,
    clippy::ref_as_ptr,
    clippy::too_many_lines,
    clippy::uninlined_format_args,
    clippy::unwrap_or_default
)]
//!
//! Exposes Win32 IP Helper wrappers, process queries, and registry checks.

pub mod adapters;
pub mod error;
pub mod processes;
pub mod registry;

pub use adapters::{RawInterfaceCounters, get_adapters, get_interface_counters};
pub use error::WindowsError;
pub use processes::get_running_docker_processes;
pub use registry::{
    format_windows_version, get_windows_version, get_wsl_distros_from_registry,
    is_autostart_enabled, is_docker_desktop_installed, is_elevated, set_autostart,
};

/// Returns whether this build target is Windows.
#[must_use]
pub const fn is_windows_target() -> bool {
    cfg!(windows)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_is_windows_target() {
        assert_eq!(is_windows_target(), cfg!(windows));
    }

    #[test]
    fn test_get_windows_version() {
        let ver = get_windows_version();
        assert!(!ver.is_empty());
    }

    #[test]
    fn test_get_running_docker_processes() {
        let _procs = get_running_docker_processes();
    }

    #[test]
    fn test_is_elevated() {
        let _elevated = is_elevated();
    }

    #[test]
    fn test_set_autostart() {
        let _ = set_autostart(false);
    }

    #[test]
    fn test_is_autostart_enabled() {
        let _enabled = is_autostart_enabled();
    }

    #[test]
    fn test_format_windows_version_win11_normalization() {
        assert_eq!(
            format_windows_version("Windows 10 Pro", "26300", "24H2"),
            "Windows 11 Pro Version 24H2 (Build 26300)"
        );
        assert_eq!(
            format_windows_version("Windows 10 Home", "22000", ""),
            "Windows 11 Home (Build 22000)"
        );
        assert_eq!(
            format_windows_version("Windows 10 Pro", "19045", "22H2"),
            "Windows 10 Pro Version 22H2 (Build 19045)"
        );
    }
}
