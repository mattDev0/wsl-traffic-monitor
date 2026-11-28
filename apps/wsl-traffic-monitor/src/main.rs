//! Application entry point for WSL Traffic Monitor.
#![windows_subsystem = "windows"]

use std::env;
use std::process;
#[allow(unused_imports)]
use wsl_traffic_core::format_speed;
use wsl_traffic_diagnostics::{format_report_as_json, format_report_as_text, generate_report};

#[allow(clippy::too_many_lines)]
fn main() {
    let args: Vec<String> = env::args().collect();

    if args.len() > 1 {
        #[cfg(windows)]
        #[allow(unsafe_code)]
        unsafe {
            use windows::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
            let _ = AttachConsole(ATTACH_PARENT_PROCESS);
        }
    }

    let mut print_json = false;
    let mut run_diagnostics = false;

    for arg in args.iter().skip(1) {
        match arg.as_str() {
            "-j" | "--json" => {
                print_json = true;
                run_diagnostics = true;
            }
            "-d" | "--diagnostics" => {
                run_diagnostics = true;
            }
            "-v" | "--version" => {
                println!("WSL Traffic Monitor v{}", env!("CARGO_PKG_VERSION"));
                return;
            }
            "-h" | "--help" => {
                print_help();
                return;
            }
            other => {
                eprintln!("Unknown argument: {other}");
                print_help();
                process::exit(1);
            }
        }
    }

    if run_diagnostics {
        match generate_report() {
            Ok(report) => {
                if print_json {
                    match format_report_as_json(&report) {
                        Ok(json) => println!("{json}"),
                        Err(e) => {
                            eprintln!("Error formatting report as JSON: {e}");
                            process::exit(1);
                        }
                    }
                } else {
                    let text = format_report_as_text(&report);
                    println!("{text}");
                }
            }
            Err(e) => {
                eprintln!("Error generating diagnostics report: {e}");
                process::exit(1);
            }
        }
        return;
    }

    // Default behavior: Run the active monitoring service and the UI
    #[cfg(windows)]
    #[allow(unsafe_code)]
    let _single_instance_guard = unsafe {
        use windows::Win32::Foundation::ERROR_ALREADY_EXISTS;
        use windows::Win32::System::Threading::CreateMutexW;
        use windows::core::w;

        let handle = CreateMutexW(
            None,
            true,
            w!("Local\\WslTrafficMonitorSingleInstanceMutex"),
        );
        if windows::Win32::Foundation::GetLastError() == ERROR_ALREADY_EXISTS {
            eprintln!("WSL Traffic Monitor is already running.");
            return;
        }
        handle
    };

    let settings = {
        #[allow(unused_mut)]
        let mut loaded = wsl_traffic_storage::load_settings();
        #[cfg(windows)]
        {
            let registry_autostart = wsl_traffic_windows::is_autostart_enabled();
            if loaded.run_at_startup != registry_autostart {
                loaded.run_at_startup = registry_autostart;
                if wsl_traffic_storage::load_settings_if_exists().is_some() {
                    let _ = wsl_traffic_storage::save_settings(&loaded);
                }
            }
        }
        loaded
    };
    let mut service = wsl_traffic_monitor::WslTrafficMonitorService::new();

    // Start background sampling at config interval (default: 1000ms)
    let interval = std::time::Duration::from_millis(settings.poll_interval_ms);
    if let Err(e) = service.start(interval) {
        eprintln!("Failed to start monitor service: {e}");
        process::exit(1);
    }

    #[cfg(windows)]
    {
        println!("Starting native Windows system tray UI...");
        if let Err(e) = wsl_traffic_ui::run_ui(service, settings) {
            eprintln!("UI error: {e}");
            process::exit(1);
        }
    }

    #[cfg(not(windows))]
    {
        println!("System tray UI is only supported on Windows.");
        println!(
            "Starting real-time CLI monitor (polling every {}ms, Ctrl+C to exit)...",
            settings.poll_interval_ms
        );

        loop {
            std::thread::sleep(interval);
            let snapshot = service.get_snapshot();
            let label = snapshot.error_state.as_deref().unwrap_or("OK");
            println!(
                "Status: {:?} (Error: {}) | Down: {} | Up: {} | Confidence: {:?}",
                snapshot.status,
                label,
                format_speed(snapshot.download_speed, settings.speed_unit),
                format_speed(snapshot.upload_speed, settings.speed_unit),
                snapshot.confidence
            );
        }
    }
}

fn print_help() {
    println!("WSL Traffic Monitor v{}", env!("CARGO_PKG_VERSION"));
    println!();
    println!("Usage: wsl-traffic-monitor [options]");
    println!();
    println!("Options:");
    println!("  -d, --diagnostics  Output the diagnostics report");
    println!("  -j, --json         Output the diagnostics report in structured JSON format");
    println!("  -v, --version      Show version information");
    println!("  -h, --help         Show this help message");
}
