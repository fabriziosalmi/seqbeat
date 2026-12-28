# SeqBeat User Manual (EN)

SeqBeat is a Session and Arrangement workstation for macOS built around a realtime-safe Rust audio engine and a native SwiftUI + Metal interface.

## 1. Architecture & Limits

- **Engine**: Rust (`engine/`), zero allocations and zero locks inside the audio callback (verified by `tests/rt_alloc.rs`).
- **Interface**: SwiftUI + AppKit + Metal timeline (`app/`).
- **Project limits**: 16 tracks, 8 return tracks (A–H), 4 MIDI FX and 8 Audio FX per track, 512 scenes, 256 arrangement clips per track.
- **Audio I/O**: CoreAudio output with hot-swap device/sample-rate recovery and optional **Cue Out 3–4 (Solo-as-Cue)** for 4+ channel interfaces.

![Signal Flow](diagrams/signal-flow-en.svg)

## 2. Views, Themes & Auto-Hide

Open the **View** menu to switch appearance and control density live (persisted in `UserDefaults`):

- **Theme / Skin**: `Dark Studio`, `High Contrast Stage`, `Classic Warm`, `Slate Blue`.
- **Knob Style**: `Arc`, `Filled Cap`, `Dot Ring`.
- **Strip Width**: `Compact` (84 pt), `Normal` (112 pt), `Wide` (136 pt).
- **Section Toggles**:
  - `Browser` (`Cmd+Opt+B`)
  - `Mixer` (`Cmd+Opt+M`)
  - `Sends` (`Cmd+Opt+S`)
  - `Track I/O`, `Channel Pan`, `Channel Meters`, `Return Tracks`
  - `Arrangement Returns & Master`
  - `Clip and Device Panel` (`Cmd+Opt+D`)

Hiding `Track I/O`, `Channel Pan`, or `Channel Meters` dynamically shrinks the mixer strip and returns vertical space directly to the Session clip grid.

## 3. Controls & Precision Input

- **Knob**: Drag vertically (`Shift` for fine). Double-click knob to reset to default. Double-click the value readout to enter a percentage (`0–100`).
- **Fader**: Piecewise DAW curve (`-inf` to `+6 dB`, unity `0.0 dB` at 75% travel). Drag vertically (`Shift` for fine), double-click for `0.0 dB`, right-click for quick values (`0.0`, `-6`, `-12`, `-inf`).
- **A/B Crossfader**: Horizontal flat fader with center detent, `Shift` fine drag, double-click reset to center (`0.5`).
- **Disabled / Locked States**: Controls honor `@Environment(\.isEnabled)` visually and interactively.

## 4. Mixer, Returns & PDC

- Every track has post-fader or pre-fader sends into Returns **A–H**.
- Returns support forward-only return-to-return sends (`src < dst`), preventing feedback loops.
- **Delay Compensation (PDC)**: Direct track paths, pre-fader taps (`pdc_pre`), post-fader sends, and forward-chained returns (`ret_in`) are all time-aligned to arrive at the Master bus at `T + R` frames.
- Return Pre/Post routing, return-to-return sends, and global launch quantization are persisted in the `.seqbeat` project file and covered by Undo/Redo.

![PDC & Return Chains](diagrams/pdc-returns-en.svg)

## 5. Follow Actions & Global Quantization

Session clips support Follow Actions triggered after `followAfterTicks` (or the clip length when `0`):
- `None`, `Next`, `Previous`, `First`, `Stop`, `Any`, `Again`.

Global quantization (`None`, `1/4`, `1/2`, `1`, `2`, `4` bars) governs clip and scene launch timing and is saved with the project.

## 6. Live Performance Tools

- **Stage Overlay** (`Cmd+Shift+P`): High-contrast telemetry (BPM, Position, Set Timer, CPU, GR, latency, audio health) and quick scene launch.
- **Stage Lock** (`Cmd+L`): Guards destructive edits across menus, Session headers/slots, Arrangement headers, and canvas keyboard shortcuts.
- **A/B Performance Crossfader**: Capture Snapshot A and Snapshot B across mixer/device parameters, morph continuously, or snap back with `Drop A`.
- **Master Freeze**: 16-second stereo ring buffer (covers 4 bars down to 60 BPM) with click-free ~4 ms entry/exit crossfade.
- **Pre-Flight Check & Stage Bundle**: Packages project, samples, and cached peak/onset files (`Peaks/*.peaks`) into a portable bundle loaded cleanly on any Mac.

## 7. MIDI Learn & Feedback

- Press `Cmd+Shift+M` to toggle MIDI Map Mode.
- Supported targets include track Volume, Pan, Sends, Mute, Solo, Scenes, device parameters, Crossfader, Drop A, Play, Stop, Stop All, Tap Tempo, and Tempo Nudge.
- Outgoing LED feedback is throttled (`15 ms` per target) with echo-loop suppression.
- MIDI mappings are undoable and persisted in the project file.

## 8. Build & Verify

```bash
make test    # Rust engine unit & integration tests (incl. rt_alloc)
make parity  # 13-track + 2-return offline stress benchmark
make app     # Builds build/SeqBeat.app
make dmg     # Packages build/SeqBeat.dmg
```
