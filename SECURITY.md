# Security Policy

## Supported Versions

SeqBeat is currently under active pre-1.0 development. Security fixes are applied to the latest release on `main`.

## Reporting a Vulnerability

If you discover a security vulnerability (for example, a memory-safety issue in the Rust engine or FFI boundary, malformed project/`.als` parsing, or unsafe plugin/file handling), please report it privately rather than opening a public issue.

- Use GitHub Security Advisories (private vulnerability reporting) on the repository.
- Include reproduction steps, affected version/commit, and impact assessment.

We will acknowledge reports within 5 business days and coordinate a fix and disclosure timeline with you.

## Scope Notes

- SeqBeat hosts third-party macOS Audio Unit (AUv2) plugins inside its process space; crashes or vulnerabilities inside third-party plugin binaries should also be reported to the respective plugin vendor.
- Audio files and `.als` / `.seqbeat` project files should be treated as untrusted input when shared from unknown sources.
