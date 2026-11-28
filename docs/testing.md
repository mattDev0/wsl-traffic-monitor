# Testing Strategy

This document describes the automated test layers and manual host verification checklist for WSL Traffic Monitor.

## Unit Tests

Each crate owns pure unit tests for its domain logic without requiring live WSL or Win32 runtime state:
- `wsl-traffic-core`: speed formatting (`Bytes` and `Bits`, full and compact) and confidence types.
- `wsl-traffic-storage`: settings sanitization/clamping, legacy coordinate migration, `redb` corruption archival vs lock preservation, and usage flush roundtrips.
- `wsl-traffic-wsl`: `.wslconfig` INI parsing, UTF-16/UTF-8 decoding, and localized `wsl.exe -l -v` state parsing.
- `wsl-traffic-monitor`: adapter classification, NAT directionality, exact delta math, counter resets, sleep/resume gaps, disconnected backoff, and service lifecycle.
- `wsl-traffic-ui`: tray icon RGBA coverage premultiplication, sparkline ring-buffer math, and history aggregation/formatting.
- `wsl-traffic-diagnostics` & `wsl-traffic-agent-protocol`: report formatting and protocol serialization.

## Integration Tests

Integration tests should use recorded adapter snapshots and synthetic counter deltas before touching live machine state.

Live WSL, Docker Desktop, ETW, or Windows networking tests should be explicitly opt-in because they depend on host configuration and permissions.

## CI

CI runs on Windows and Linux:

- formatting check
- clippy across all targets
- tests across all targets
- docs build without dependencies

Linux CI exists to keep platform-neutral crates honest. Windows CI is required before any platform integration is considered complete.
