# WSL Traffic Monitor

![WSL Traffic Monitor floating HUD and Usage History window on Windows 11](docs/assets/screenshot.png)

WSL Traffic Monitor is a lightweight native Windows application for measuring WSL2 network traffic and showing real-time upload/download speeds in a system tray icon and floating HUD overlay.

## Features

- **Native Tray & Dynamic Speed Icon**: Renders live download/upload rates with per-pixel alpha directly in the Windows notification area, with left-click overlay toggle and right-click controls.
- **Windows 11 Dark-Glass Floating HUD**: Compact, draggable, Per-Monitor V2 DPI-aware overlay with rounded corners, live 48-sample dual-series sparkline, confidence status badge, and double-click shortcut to history.
- **Native Dark-Mode Usage History**: Dedicated Usage History window backed by `redb` with **Daily (7d)** and **Hourly (24h)** views, summary cards, and proportional breakdown bars.
- **Accurate NAT Isolation**: Polls the WSL2 Hyper-V virtual adapter directly via IP Helper `GetIfEntry2` (0% rounded CPU and ~2-3 MB private memory, ~18 MB working set, observed on Windows 11).
- **Read-Only `.wslconfig` Safety**: Explicitly detects `mirrored`, `virtioproxy`, and `none` networking modes as `[UNSUPPORTED]` without ever modifying user configuration.
- **Diagnostics Export & CLI**: Export sanitized host/WSL/Docker/adapter diagnostics as text (`-d`) or JSON (`-j`).

## Known Limitations

- **Networking Modes**: NAT mode is fully supported for host-side tracking. Mirrored, VirtioProxy, and `none` modes are detected in `.wslconfig` and safely reported as unsupported without mutating user config.
- **Docker Desktop**: Docker installations and WSL backend VMs are detected to adjust confidence scoring (`Medium`), as Docker NAT traffic shares the WSL virtual adapter and is not separated out.
- **Code Signing**: Release binaries are currently **unsigned** (no paid Authenticode certificate), so Windows SmartScreen warns on first run (*More info -> Run anyway*). Every release includes SHA-256 checksums (`SHA256SUMS.txt`) and GitHub Build Provenance Attestations so you can verify artifact integrity before running. See [ADR 0001](docs/adr/0001-code-signing-strategy.md).
- **Windows Smoke Verification**: Extended multi-day soak testing and mixed-DPI multi-monitor checks remain manual items in [docs/windows_smoke_test_checklist.md](docs/windows_smoke_test_checklist.md).

## Demo

![Floating HUD updating live during a WSL download](docs/assets/demo.gif)

## Installation

Download from the [latest release](https://github.com/mattDev0/wsl-traffic-monitor/releases):

- **`wsl-traffic-monitor-<version>-setup.exe`** — per-user installer. No administrator rights required, includes an optional "Start when I sign in" task, and prompts if an existing instance is running during upgrade/uninstall.
- **`wsl-traffic-monitor-<version>-windows-x64.zip`** — portable build.

Prefer the installer if you want the app to run at sign-in. Autostart records the executable's current path, so with the portable build, moving the folder breaks startup.

Requires Windows 10 version 1903 or later (x64).

### Verifying Downloads

```powershell
# Verify GitHub Build Provenance (requires GitHub CLI)
gh attestation verify .\wsl-traffic-monitor-<version>-setup.exe --owner mattDev0

# Verify SHA-256 checksum against SHA256SUMS.txt
Get-FileHash -Algorithm SHA256 .\wsl-traffic-monitor-<version>-setup.exe
```

## Running the Application & Diagnostics

To cross-compile the Windows binary from Linux:
```bash
cargo build --release --target x86_64-pc-windows-gnu --package wsl-traffic-monitor-app
```
Output: `target/x86_64-pc-windows-gnu/release/wsl-traffic-monitor.exe`.

On a Windows host:
```cmd
# Run background monitor, tray icon, and floating HUD:
wsl-traffic-monitor.exe

# Print diagnostics report in text or structured JSON:
wsl-traffic-monitor.exe --diagnostics
wsl-traffic-monitor.exe --json
```

> **PowerShell note**: Because `wsl-traffic-monitor.exe` uses the Windows GUI subsystem (so normal launches don't flash a console window), interactive PowerShell does not wait for stdout unless piped — e.g. `.\wsl-traffic-monitor.exe --diagnostics | Out-String`.

## Workspace Layout

- `apps/wsl-traffic-monitor`: Application entry point, version resources, CLI diagnostics, and Phase 0 experiment harness.
- `apps/wsl-traffic-helper`: Early prototype Linux guest helper (Phase 4, not yet integrated).
- `crates/wsl-traffic-core`: Shared domain types, speed formatting, and constants.
- `crates/wsl-traffic-windows`: Native Win32 API bindings (`GetIfEntry2`, registry, process checks, autostart).
- `crates/wsl-traffic-wsl`: WSL discovery, localized `wsl.exe` parsing, and read-only `.wslconfig` inspector.
- `crates/wsl-traffic-monitor`: Core sampling engine, adapter classifier, and state machine.
- `crates/wsl-traffic-ui`: System tray UI, floating HUD overlay with sparkline, and dark-mode Usage History window.
- `crates/wsl-traffic-storage`: Validated user settings and `redb` history database with corruption recovery.
- `crates/wsl-traffic-diagnostics`: Diagnostic report generator and text/JSON export.
- `crates/wsl-traffic-agent-protocol`: Protocol types reserved for optional guest communication.

## Development

Required: Rust stable 1.85 or newer.

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --all-targets
cargo doc --workspace --no-deps
```

## Documentation

- [Architecture](docs/architecture.md)
- [Empirical Validation Report](docs/validation_report.md)
- [Windows Smoke-Test Checklist](docs/windows_smoke_test_checklist.md)
- [Code Signing Strategy (ADR 0001)](docs/adr/0001-code-signing-strategy.md)
- [Roadmap](docs/roadmap.md)
- [Changelog](CHANGELOG.md)
