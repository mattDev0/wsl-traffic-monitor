# ADR 0001: Code Signing Strategy for Windows Release Binaries

- **Status**: Superseded (2026-11-28) — switched to zero-cost Build Provenance Attestations; Azure Trusted Signing dropped due to monthly fee
- **Date**: 2026-08-01 (updated 2026-11-28)
- **Deciders**: Maintainer
- **Technical Story**: Windows Tray Application Trust & SmartScreen Friction

## Context and Problem Statement

`wsl-traffic-monitor` is a native Windows system tray application distributed as an installer (`wsl-traffic-monitor-<version>-setup.exe`) and a standalone portable archive (`wsl-traffic-monitor-<version>-windows-x64.zip`).

When users download and run unsigned executables on Windows 10/11:
1. **Windows Defender SmartScreen** displays a warning banner ("Windows protected your PC – Unknown Publisher").
2. **User Experience & Trust** suffer unless users can independently verify artifact integrity and provenance.

## Update (2026-11-28): Why Azure Trusted Signing Was Dropped

Azure Trusted Signing (Basic SKU) was initially provisioned on 2026-08-09 (`rg-wsl-traffic-monitor` / `wsl-traffic-signing` in `eastus`), but remained blocked on manual Microsoft identity validation and carries an ongoing **~$10/month** subscription cost even while unused. Because `wsl-traffic-monitor` is a zero-budget open-source project, recurring paid signing fees are not sustainable.

> **Cleanup note**: Remove the `wsl-traffic-signing` account / `rg-wsl-traffic-monitor` resource group in Azure Portal so no further charges accrue.

## Decision Drivers

- **$0 Cost**: Must be completely free for an open-source project.
- **Automated CI/CD Integration**: Must run non-interactively in `.github/workflows/release.yml`.
- **Verifiable Integrity**: Users must be able to verify that binaries were built directly from the tagged commit in GitHub Actions without tampering.

## Adopted Zero-Cost Strategy

1. **GitHub Artifact Build Provenance Attestations (`actions/attest-build-provenance@v2`) — Active ($0)**:
   - Cryptographically binds both the setup installer and portable ZIP to the exact GitHub Actions workflow run and source commit via Sigstore/OIDC.
   - Verifiable locally with GitHub CLI:
     ```powershell
     gh attestation verify .\wsl-traffic-monitor-<version>-setup.exe --owner mattDev0
     ```
2. **SHA-256 Checksums (`SHA256SUMS.txt`) — Active ($0)**:
   - Generated and verified in CI for every release asset.
   - Verifiable in PowerShell:
     ```powershell
     Get-FileHash -Algorithm SHA256 .\wsl-traffic-monitor-<version>-setup.exe
     ```
3. **Honest SmartScreen Guidance**:
   - Release notes and `README.md` clearly state that binaries are Authenticode-unsigned and explain how to verify integrity before choosing *More info -> Run anyway*.
4. **Future Free Authenticode Path (`$0`)**:
   - Apply to the **[SignPath Foundation](https://signpath.org/)** open-source code signing program (free Authenticode signing for qualifying `GPL-3.0-or-later` OSS projects) once v0.7.x stabilizes.
