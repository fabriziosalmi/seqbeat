# Contributing to SeqBeat

Thank you for considering contributing to SeqBeat. This document explains the process and expectations for contributions.

## Licensing

SeqBeat is licensed under the **PolyForm Noncommercial License 1.0.0** (see [LICENSE](LICENSE)). All contributions are subject to the [Contributor License Agreement (CLA)](CLA.md): sign it once, in your first Pull Request. By signing, you grant SeqBeat an unrestricted license to use your contribution in both open-source and commercial contexts, while you retain full ownership of your work.

Audio Units that SeqBeat hosts, such as OldSchoolBox, are separate programs under their own licences.

## Getting Started

Requirements: macOS 14 or later, a Rust toolchain, Swift 6 (Xcode command line tools).

1. `make test` runs the engine tests.
2. `make app` builds `build/SeqBeat.app`; `make run` builds and opens it.
3. The app has self tests that drive it end to end. Run the bundle's executable with `SEQBEAT_SELFTEST=<output dir>` and, for a specific one, `SEQBEAT_SELFTEST_MODE=` `undo`, `returns`, `stream`, `ui`, `midifx`, `m2` or `live` (see the `SelfTest*.swift` files for what each checks and the variables it reads). Each writes `state.json` and screenshots into the output dir, which must exist.

## Code Standards

- **Audio thread**: nothing on the audio thread allocates, frees, locks or waits. `engine/tests/rt_alloc.rs` checks the callback with a counting allocator; new engine commands and devices go into it.
- **Tests**: a change of behaviour comes with a test, and the test must fail when the change is taken out. Measured claims in the README come from a test or a self test.
- **Dependencies**: a new Rust dependency must have a licence compatible with SeqBeat's. After changing dependencies, run `python3 -I scripts/third_party.py` to regenerate `THIRD_PARTY_LICENSES.txt`.
- **Lint**: `cargo clippy --release --all-targets` in `engine/` stays clean.

## What Needs Discussion First

Open an issue before working on:

- Architectural changes (engine threading, project file format, the audio graph).
- New dependencies.
- Features that change the default user experience.

## Response Times

This is a solo-maintained project. Pull request reviews may take a few days.
