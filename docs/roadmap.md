# Roadmap

## Phase 0: Validation Harness

- [x] Scaffold the workspace and CI.
- [x] Build a CLI diagnostic harness for adapter inventory and counter experiments.
- [x] Validate WSL NAT-mode adapter selection.
- [x] Validate upload/download direction mapping.
- [x] Measure polling overhead.

## Phase 1: MVP

- [x] Implement WSL NAT-mode interface-counter monitoring.
- [x] Add native Windows tray/taskbar display.
- [x] Add measurement confidence reporting.
- [x] Add user settings for units and poll interval.

## Phase 2: History and Detection

- [x] Add rolling usage history.
- [x] Improve adapter scoring.
- [x] Detect Docker Desktop interference.
- [x] Add network-change and WSL lifecycle handling.
- [x] Add diagnostics export.

## Phase 3: Advanced Networking Modes

- [x] Identify mirrored networking and VirtioProxy behaviors.
- [x] Update monitor to explicitly detect and reject mirrored/VirtioProxy/none modes.
- [x] Provide graceful read-only host-side fallbacks (Unsupported Networking Mode state).

## Phase 4: Optional Guest Attribution

- [x] Prototype a Linux-side helper (`apps/wsl-traffic-helper`) and protocol (`crates/wsl-traffic-agent-protocol`).
- [ ] Evaluate per-distro and per-process feasibility on live WSL2.
- [ ] Integrate host-to-guest IPC and permissions model (deferred past v0.7).

## Phase 5: v0.6–v0.7 Stabilization Milestone

- [x] Reconcile status wording across `README.md`, `docs/roadmap.md`, and `CHANGELOG.md`.
- [x] Audit production `unwrap()` calls and add poison-safe mutex lock recovery.
- [x] Execute initial Windows soak & smoke test matrix (`docs/windows_smoke_test_checklist.md` for v0.6).
- [x] Harden GitHub Actions release workflow artifact validation and tag/version verification.
- [x] Publish Code-Signing Architecture Decision Record (`docs/adr/0001-code-signing-strategy.md`).
- [x] Redesign floating HUD overlay (live sparkline, Windows 11 DWM styling) and native dark-mode Usage History window.
- [x] Eliminate background `wsl.exe` polling storm, serialize `redb` history access, hot-reload `settings.json`, and preserve installer autostart.

## Phase 6: Release & Distribution

- [x] Harden autostart behavior (`is_autostart_enabled` query & path double-quoting).
- [x] Add storage recovery policy (`redb` timestamped corruption fallback + lock preservation).
- [x] Define plugin architecture design (`docs/plugin_architecture.md`).
- [x] Implement GitHub Actions release build, Inno Setup installer, `SHA256SUMS.txt`, and free GitHub Build Provenance Attestations (`.github/workflows/release.yml`).
- [ ] Complete v0.7.0 Windows smoke verification pass (`docs/windows_smoke_test_checklist.md`).
- [ ] Apply for free OSS Authenticode signing via SignPath Foundation (optional, post-v0.7).
