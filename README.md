# SeqBeat

A small Session and Arrangement workstation for macOS, built to host Audio Unit
instruments such as OldSchoolBox. The audio engine is Rust (sample-accurate, no
allocation in the audio callback); the app is SwiftUI with a Metal arrangement view.

## Build

Requirements: macOS 14 or later, a Rust toolchain, Swift 6 (Xcode command line tools).

| Command     | What it does                                                    |
|-------------|-----------------------------------------------------------------|
| `make test` | Engine tests, including the zero-allocation audio callback test |
| `make app`  | Builds `build/SeqBeat.app` (ad-hoc signed)                      |
| `make selftest` | Runs the app's self tests (Live device mapping, undo, MIDI effects) and checks their results |
| `make run`  | Builds and opens the app                                        |
| `make dmg`  | Builds `build/SeqBeat.dmg` with the app and an Applications link |
| `make probe`| Renders an installed Audio Unit offline and reports timing      |

The disk image is signed ad hoc and not notarized: it opens without a warning on
the Mac that built it. On another Mac, Gatekeeper asks for confirmation.

## Using it

**Browser.** The sidebar lists SeqBeat's instruments, MIDI effects (sorted alphabetically),
audio effects grouped by category (EQ & Filters, Dynamics, Drive & Color, Time & Space,
Utilities), the Audio Units installed on the Mac grouped by maker, and the audio files
of a folder you choose, as a folder tree (at most 2000 files). Double-click an item, or
press Return on it, to add it to the selected track; drag a device onto a track header
(Session or Arrangement) or onto the Devices panel, and a sample onto a slot or the
arrangement. An instrument goes on a MIDI track only: dropped elsewhere it is refused
with a message, and double-clicked with no MIDI track selected it gets a new one. A MIDI
effect also goes on a MIDI track only, and is refused elsewhere. Cmd-F opens the sidebar
if hidden and focuses the search field. The search shows every match, with the sections,
categories and makers opened; Return in the search field moves to the first match, Esc
clears it. The arrow keys walk the list: Right opens a section, maker or folder, Left
closes it or goes up to the row it sits under. Sections and makers stay as you leave
them (Apple's some 30 Audio Units start closed). The sidebar is shown and hidden with
the button left of the SeqBeat name, View > Browser or Cmd-Option-B, and its right edge
sets its width from 180 to 400 pt; both are kept between launches. A name too long for
the sidebar is cut at its end (a file name in the middle, so its extension shows), and
the whole name shows when the pointer rests on it.

**Tracks.** MIDI tracks hold MIDI effects, an instrument (the built-in Drum Synth or an
Audio Unit) and audio effects. Audio tracks play samples into their effects. Up to 16
tracks, 8 return tracks, 4 MIDI effects and 8 audio effects per track, 512 scenes, 256
arrangement clips per track.

**MIDI effects.** They change a MIDI track's notes before its instrument, in the order
shown left of the instrument in the Devices panel (the arrows move them).
- Arpeggiator: plays the held notes one at a time, Up, Down, Up-Down, Random or As
  Played, at 1/32, 1/16 triplets, 1/16, 1/8 triplets, 1/8 or 1/4, over 1 to 4
  octaves, each step held for 5 to 100% of it (Gate). Steps fall on the beat grid, also
  after a move of the song position; at most 16 held notes.
- Chord: adds up to four notes, -24 to +24 semitones from each played note (+7 and +12
  to start), at a share of its velocity. Two played notes that give the same pitch
  share it: it ends with the last of them.
- Scale: moves each note to the nearest note of a scale (Major, Minor, Dorian,
  Phrygian, Lydian, Mixolydian, Harmonic Minor, Minor or Major Pentatonic) on any
  root; halfway between two, it takes the lower.
- Note Length: every note lasts a set length, 1/64 to 4 bars, times a Gate of 10 to
  200%, whatever the clip's note length.
- Velocity: reshapes velocities with a curve (Drive), an output range and a random
  spread of up to 64.

No note is left sounding: a stop, a launch, a move of the song position (on a track
playing the arrangement) and every change to the chain (adding, removing, moving or switching an effect, replacing the
instrument) release the notes the effects play, and a guard before the instrument drops
note-offs for notes it does not hear and ends a sounding note before it starts again.
In the engine tests the instrument hears every note end, with no note-off for a silent
note, through 8000 random launches, stops, moves, tempo changes and chain edits, and
each effect does the same on its own under random notes, tempos, song moves and
parameters, in blocks of 1 to 700 frames. The effects run on the audio thread without
allocating and add no latency.

**Audio effects.** Besides Filter, Drive, Delay, Reverb and Crusher:
- EQ Three: a DJ-style three-band EQ. Linkwitz-Riley crossovers at Low Freq (40 to 1000
  Hz) and High Freq (1 to 12 kHz), 24 or 48 dB per octave (Slope), split the signal into
  three bands that sum back flat: at 0 dB the output is within 0.01 dB of the input from
  30 Hz to 20 kHz, at both slopes. Each band goes from -70 dB, where it is cut off (a
  kill), to +12 dB; gain changes glide over a few milliseconds. In the engine tests a
  killed low band is down 55.9 dB at 50 Hz (111.8 dB at 48 dB per octave), a killed high
  band 53.4 dB at 10 kHz, and a killed mid band 31.1 dB at 1 kHz (between crossovers at
  250 Hz and 2.5 kHz, the neighbouring bands still pass part of it).
- Compressor: Threshold, Ratio (up to 20:1), Attack, Release, Makeup (-24 to +24 dB) and Mix.
- EQ Eight: eight bands in series, each On, Type (Low Cut 48 or 12 dB per octave, Low
  Shelf, Bell, Notch, High Shelf, High Cut 12 or 48), Freq (10 Hz to 22 kHz), Gain (-15
  to +15 dB) and Q; the bands act on both channels, on the left or right one, or on the
  mid or side signal (Channel). Scale multiplies every band's gain, Output follows. A
  band that is off, or a bell or shelf at 0 dB, is skipped, and at the defaults the output
  is the input, bit for bit. The 48 dB cuts are 8th-order Butterworth filters (the band's Q
  scales their most resonant section). In the engine tests a bell of +6 dB at 1 kHz
  measures +6.000 dB, a 48 dB low cut at 100 Hz -3.01 dB there and -48.16 dB an octave
  below, a 12 dB one -12.30 dB an octave below, a -12 dB low shelf -6.00 dB at its
  frequency, and a band on the mid signal leaves a pure side signal within 0.0001 dB.
  Its card in the Devices panel draws the response of the eight bands together (plus a
  dashed curve for the selected band when it plays), computed
  with the engine's formulas (in the app self test it reads +6.00 dB at a +6 dB bell's
  frequency, -3.01 dB at a 48 dB low cut's and -48.17 dB an octave below), with a numbered
  handle per band that is on: dragging one across sets its Freq, up and down its Gain, and
  the handle keeps the offset at which it was grabbed. One drag is one undo step, which
  puts back both values; a click only picks the band. The buttons 1 to 8 pick the band the
  knobs below the curve show (hovering shows its type and frequency, and controls dim
  when the band is off). The self test drives the drag's logic, not the mouse
  gesture itself: posted mouse events do not reach it while the app is in the background.
- Multiband Dynamics: crossovers like EQ Three's (24 dB per octave, Low Split and High
  Split) make three bands that sum back flat; each band has its Input gain, a threshold
  and ratio above (Above) and below (Below), Attack, Release and Output. A ratio above 1
  pulls the level toward its threshold (above it: compression; below it: upward
  compression), below 1 pushes it away (expansion); 100:1 stands for infinity. Amount
  moves every ratio between 1:1 and its setting, Time scales every attack and release.
  The level is the band's RMS (power averaged over 30 ms) or peak, both channels
  together, with a hard or soft (6 dB) knee; below -80 dBFS it counts as -80, and upward
  compression gives at most +24 dB, so it does not lift silence, or a hit after a long
  silence, without end. In the engine tests, 10.97 dB over a
  -20 dB threshold at 4:1 gives -8.224 dB (predicted -8.23), at Amount 50% -4.112 dB, and
  13.01 dB under a threshold at 2:1 below gives +6.502 dB.
- Limiter: the master's lookahead limiter (see below) as an effect: Gain into it (-24 to
  +24 dB), Ceiling, Release, Lookahead (1.5, 3 or 6 ms) and Sample or True Peak (the
  default). Its output comes as late as its lookahead (177 frames at 3 ms True Peak), and
  delay compensation keeps the other tracks with it. In the engine tests: noise peaking at +12
  dBFS, with up to 24 dB of Gain, never passes the ceiling, below the ceiling the output is the input bit for
  bit, and after a cut to a tenth the gain is back within 1 dB in 212.8 ms at a 100 ms
  release.
- Utility: Gain (-36 to +36 dB), Mute, Balance, stereo Width (0 to 400%), phase invert per
  channel, and Bass Mono: below Bass Freq (50 to 500 Hz) the side signal is taken out,
  through a Linkwitz-Riley crossover (at 120 Hz, a side signal at 40 Hz comes out 38.3 dB
  down, at 1 kHz unchanged). At its defaults the output is the input, bit for bit.
- Saturator: six curves (Analog Clip, Soft Sine, Medium Curve, Hard Curve, Sine Fold,
  Digital Clip), Drive (-12 to +36 dB), Output and Mix.
- Drum Buss: Trim, a fixed compressor (Comp), Drive, Crunch (distortion above 1 kHz),
  Damp (a low-pass), Transients (-100 to +100%), Boom (a low band from 30 to 90 Hz that
  rings after each hit, with Decay), Mix and Output. In the engine tests Boom at 100%
  lifts 60 Hz by 11.4 dB, and Transients moves the first 5 ms of a hit against its body
  from 9.4 dB to 25.2 dB (+100%) or -15.0 dB (-100%).
- Auto Filter: Low Pass, Band Pass, High Pass or Notch with Cutoff and Resonance, moved by
  an envelope follower (amount, attack, release) and an LFO (six shapes, in Hz or synced
  from 1/16 to 8 bars, with a stereo phase offset). Synced, the LFO takes its phase from the
  song position, so it lands the same way on every bar and after a move of the song
  position.

Saturator, Drive and Drum Buss run at 4x, so the harmonics they make do not fold back
into the audible band. The oversampler adds no latency (IIR half-band filters) and is flat
to 20 kHz; it delays low frequencies by 4.9 samples. In the engine tests, with a 4.5 kHz
tone driven 24 dB, the worst folded-back harmonic is between -24 and +3 dB without
oversampling and between -47 and -87 dB at 4x, depending on the curve.

**Return tracks.** Each return track is an effect chain fed by the tracks' send knobs
(one per return, A, B, ... in the track's mixer strip) and summed into the master.
Sends are post-fader: a muted track, or one silenced by another track's solo, sends
nothing; solo never silences a return. A new project starts with A Reverb and B Delay,
both at full wet. Click a return's header, or the Master header, to edit its effects
in the Devices panel. Deleting a return removes the sends to it; undo brings both back.

**Mixer and sends.** The Session mixer and its send knobs can each be hidden, from the
View menu or the S and M buttons in the Master header, so the clip grid gets the room;
the mixer also with the button next to the browser's, left of the SeqBeat name. The
clip and device panel below folds to its tab bar with the arrow at its right end, View >
Clip and Device Panel or Cmd-Option-D. Picking Clip or Devices, or adding a device from
the browser, opens it again; selecting or launching a clip leaves it folded.
At 1512x948 with three returns the grid shows 47 pt of slots with everything shown,
151 pt with the sends hidden, 384 pt with the mixer hidden and 450 pt with the panel
folded. These settings are kept between launches.

**Master limiter and meters.** After the master fader, a lookahead limiter keeps every
output sample at or below -0.3 dBFS without clipping the waveform: it sees each peak 3 ms
(144 frames at 48 kHz) ahead and brings the gain down in a ramp over that time, then
lets it back up with a 100 ms release. So the whole output comes 3 ms late, every track
alike. Below the ceiling it changes nothing. In the engine tests:
noise and bass up to +18 dB over the ceiling come out with a peak of exactly -0.300 dBFS
at a lookahead of 1.5, 3 and 6 ms, with no sample needing the instant cut kept behind it
as a safety net; below the ceiling the output is the input, bit for bit, 144 frames
later; a step to +6 dB over the ceiling brings the gain down in 144 equal steps; and after
6 dB of reduction the gain is back to -1 dB 154.0 ms after the music gets quiet. The
master strip shows the gain reduction as an orange bar (0 to 12 dB, from the top) and
"GR" in dB while the limiter works. Every strip has a peak-hold marker and a clip LED over its meters: it lights
when that output goes over 0 dBFS and stays lit until clicked. The master strip also shows
a dB scale (0, -6, -12, -24). Clicking a red overrun, disk late or read failed alert in the
transport clears the displayed alert. Select the master to set
the limiter in the Devices panel, after the master's effects: Gain into it (-24 to +24
dB), Ceiling (-24 to 0 dB), Release (1 to 1000 ms), Lookahead (1.5, 3 or 6 ms; the
output comes that much later, and a change restarts the limiter with a few ms of
silence) and Sample or True Peak. The settings are saved with the project and undoable.

True Peak (on in a new project) also holds the peaks between samples at the ceiling, as
a converter rebuilds them: it reads the input 4x interpolated (the detector of
OldSchoolBox, ITU-R BS.1770 method), and the output comes 33 samples later (3.7 ms in
all at 3 ms and 48 kHz). In the engine tests, measured with a 16x reference: the
detector reads sines from 1 to 20 kHz within 0.007 dB; a 12 kHz sine whose samples sit
just under the ceiling is 3.0 dB over it between samples in Sample mode and at the
ceiling in True Peak mode; and dense band-limited music up to +18 dB over the ceiling
comes out 2.1 dB over between samples in Sample mode and 0.014 dB over in True Peak
mode.

**Delay compensation.** A plugin that needs to look ahead outputs its audio late and
says by how much (OldSchoolBox: 105 frames, for its own limiter). SeqBeat reads that
latency from every Audio Unit and delays every other path to match, so all tracks and returns reach the master at the same time:
each track waits for the latest track, its sends leave after that wait so every return
hears the tracks aligned, each return waits for the latest return, and each track's
direct path waits for the returns as well. A device that is switched off counts as no
latency. A change of latency moves the delays at once, with a short jump in the sound.
The delay of a path is capped at 16384 frames (341 ms at 48 kHz); past that the
transport shows the latency in red with "(cut)". The transport shows the total output
latency ("lat", in ms): compensation, the master's effects and the limiter. The
playhead shows what is being heard, that much behind the engine. In the engine tests,
with exact test devices: tracks with 0 and 100 frames of latency come out in the same
sample, as do two returns with 0 and 300, a track and its send to a return with 300,
and the sends of two tracks with 0 and 100 into one return; the total latency is the
sum of the largest track, the largest return, the master's effects and the limiter
(324 frames for 100, 50, 30 and 144; 357 with True Peak); a latency raised from 0 to
200 while playing lines the tracks up again from the next block; a latency of 20000 is
cut to 16384 and flagged; and the playhead trails the song by the latency, holding at a
new position until it is heard and wrapping back across a loop. With delays in use the
audio callback still allocates nothing. On the freetekno set (OldSchoolBox tracks, 3 ms
limiter) the output latency is 249 frames: 105 plus 144.

**Session view.**
- Double-click an empty slot: new MIDI clip, or (audio track) choose a sample.
- Drop an audio file from Finder or the browser on a slot of an audio track.
- Launch a clip with its play button; scenes on the right, scrolling with the slots. Launches follow Global Quantization in the transport bar (`None`, `1/4`, `1 Bar`, `2 Bars`, `4 Bars`; default `1 Bar`). Launching a scene whose name includes a tempo (e.g. `128 BPM`) sets that BPM automatically.
- All faders default to `0.0 dB` (unity gain) with a piecewise curve (0 dB at 75% travel, 0 dB tick, Shift for fine, double-click to reset to `0.0 dB`). Return tracks sit anchored in their own section beside Master.
- Tap Tempo (`TAP`) in the transport averages the last four tap intervals and resets after 2 s. Momentary `-` / `+` buttons nudge the clock by ±3% while held (CDJ-style) without changing the set BPM.
- Press `Cmd-J` to jump to and launch any scene by number or name.
- Click `A/B` in the transport bar to open the Octatrack-style Performance Crossfader: capture Snapshot A, tweak mix/send/device parameters, capture Snapshot B, and morph continuously (or hit `Drop A` to snap back). Both the crossfader and `Drop A` are MIDI-mappable.
- Double-click a device card header (or its collapse arrow) to fold it into a narrow vertical strip with its bypass LED.
- `File > Collect & Save...` copies referenced audio files into a local `Samples/` folder next to the project. `File > Pre-Flight Check...` validates samples, streamed Peaks/onsets caches, plugins, PDC, runtime counters and clip gains. `File > Export Stage Bundle...` creates a self-contained `.seqbeat-stage/` folder with the project, `Samples/`, `Peaks/` and `preflight.txt`.
- Right-click a clip: Launch, Copy to Arrangement (at the bar of the song position), Duplicate, Delete.

**MIDI Learn.** Click `MIDI` in the transport bar to enter Map Mode. Highlighted controls
(faders, pan, sends, mute/solo, scene launch buttons, and built-in device knobs including
Drum Synth) can be clicked and bound to any incoming CoreMIDI CC or Note message.
Right-click a mapped control to clear its binding. Mappings are saved with the project.

**Drum Synth.** Each voice (Kick, Snare, Clap, Closed Hat, Open Hat, Low Tom, Hi Tom, Rim,
Box) sits in its own color-coded card with a per-voice mute button (`M`) that remembers
the previous Level.

**Arrangement view** (Tab switches views).
- Click in a lane: move the song position there. Click the ruler: same.
- Drag on the ruler: set the loop and turn it on. The loop button sits above the track headers.
- Double-click an empty spot: new one-bar MIDI clip, or (audio track) choose a sample.
- Drag a clip to move it, also to another track of the same kind. Option-drag copies it.
- Drag a clip's right edge to change its length; past the clip's content, it loops.
- Delete removes the selected clip, Cmd-D duplicates it after itself.
- Drop audio files on an audio lane, or anywhere else to get a new audio track.
- Scroll to move, Cmd-scroll or pinch to zoom. Moves snap to the grid shown; hold Cmd for sixteenths.
- Arrangement clips are copies: editing one does not change the session clip it came from.

**Audio clips.** Files of any length (WAV, AIFF, CAF, MP3, M4A, AAC, FLAC through the
macOS decoders). Off, a sample plays at its own speed from the clip start; with "Fit
sample to clip" it is re-pitched so the whole sample fills the clip. Clip gain from -36
to +12 dB. Wherever a file plays at another rate than its own (a long 44.1 kHz file on a
48 kHz engine, a re-pitched clip), the engine reads it with a windowed-sinc filter, 32
frames on each side; a clip that plays faster than its file narrows the filter with its
speed, up to 4x, so tones pushed past the Nyquist frequency are removed instead of
folding back. In the engine tests a 44.1 kHz file played at 48 kHz stays within -96 dB
of the ideal tone from 1 to 19 kHz (linear interpolation: -62 to -10 dB), and an 18 kHz
tone played 1.5 times faster leaves -85 dB (linear: -2.4 dB). Sixteen such clips use
7 to 11% of one core of an M4 Pro.

**Long files play from disk.** Files up to 30 seconds are decoded into memory and
resampled to the engine rate when loaded. Longer files keep only their first 1.25 bars
(at least one second) in memory, so a clip still starts at once; a reader thread then
keeps about four seconds ahead of each playing clip. Each track keeps the read-ahead of
its last two long files, so going back and forth between two clips does not start
over. A 16-bit
file's head stays 16-bit. The waveform of a long file appears when a background scan
of the file has finished; it is kept in `~/Library/Caches/seqbeat/Peaks` (about 0.8 MB
per 10 minutes of 44.1 kHz audio) and used again while the file keeps its size and
modification date. Nothing is written next to the samples. If the disk does not deliver in time, the missing audio
plays as silence and the transport shows "disk late" in red. When playback overtakes the
read-ahead, the reader starts again ahead of the play position, by what played during
its last read plus about a third of a second, so the gap stays one seek long: in the
engine tests, with a seek of 0.5 s, 0.8 s or 1.5 s, the audio comes back after 1.3 s,
2.0 s or 3.3 s and is then exactly the file.

**Projects.** File > Save writes a `.seqbeat` JSON file: tracks, devices and their
parameters, Audio Unit state, clips, arrangement, return tracks and sends, loop and
tempo, scene names, where each audio clip plays in its file and its Beats or Complex
mode settings, MIDI effects, MIDI mappings, and the master limiter settings (format 7; older files open as
before, with the default limiter). Samples are referenced by path (relative to the project when
possible), not copied.

**Ableton Live sets.** File > Import Live Set (Cmd-Shift-I) replaces the project with a
set's Session view. The set is only read; nothing is written next to it.
- Kept: tempo, scenes and their names, audio and MIDI tracks with name, volume, pan,
  activator and sends, return tracks with their mixer, and every Session clip. An audio
  clip keeps its file, gain, start, loop or one-shot setting, and its warp markers.
  Unwarped clips play at their own speed. Warped clips follow their markers at the set
  tempo. Clips in Live's Beats mode keep it, clips in Complex mode are time-stretched
  (see below); in the other warp modes a file that is not at the set tempo is re-pitched
  to it.
- MIDI tracks get OldSchoolBox when it is installed.
- The last switched-on Limiter on Live's master sets SeqBeat's master limiter: Gain and
  Ceiling, or with Maximize on, Threshold (as the inverse gain) and Output, as Live's
  manual describes them; Lookahead; and the ceiling mode, True Peak or not (Live's Soft
  Clip plays as Standard). The stored values of Live's Lookahead (0, 1, 2) and Mode (0,
  1, 2) are read in the manual's order, an assumption. Live's release, Auto Release and
  M/S routing are not carried over; the import summary says which were set.
- Live's EQ Three, EQ Eight, Utility, Limiter, Compressor, Multiband Dynamics, Saturator,
  Drum Buss, Delay and Auto Filter, on tracks, returns and the master, become SeqBeat's
  effect of the same name
  with their stored values, switched on or off as in the set. What does not carry over
  is listed in the summary, with how often: for example a Compressor ratio above 20:1
  plays at 20:1, Live's automatic makeup, soft knee and RMS model are not played, a
  Limiter's release is not carried over, a Delay's band-pass filter plays as a
  low-pass. Where Live does not document its stored units the import takes them from
  the manual's order and says so: EQ Three's Slope, Saturator's curves, Delay's synced
  times, Auto Filter's types and its cutoff as a note number, EQ Eight's filter types and
  its Stereo, L/R and M/S modes. Multiband Dynamics' stored ratios are read as 1 / ratio
  (1 is 1:1, 0 is infinity), an assumption, and the summary says so. On EQ Three a band
  switched off, or at -70 dB or less, is killed. An EQ Eight in L/R or M/S mode becomes
  two EQ Eights, one on each side, and a side with no band to play is not added. A
  Compressor, Saturator, Drum Buss, Delay, Overdrive or Reverb at Dry/Wet 0 passes its
  input unchanged and is not added.
- Live's Reverb becomes SeqBeat's Reverb: its Size is set so that the decay matches
  Live's Decay Time (in the engine test a Size set for 1.20 s measures 1.196 s and one set
  for 3.00 s 2.980 s, by Schroeder integration), with Stereo as Width, Predelay as it is
  and Dry/Wet as Mix. A decay outside 0.6 to 11 s plays at the nearest end. Live's early
  reflections, diffusion filters and chorus are not played, nor is Freeze; the summary
  says so.
- Live's Overdrive becomes Drive: Drive 0 to 100% as 0 to 36 dB, Tone 0 to 100% as
  500 Hz to 20 kHz evenly in octaves, Dry/Wet as Mix. These scalings are assumptions,
  and Live's band-pass and Dynamics are not played; the summary says so.
- An audio effect rack plays the one chain its chain selector gives full level (with
  a single chain, that chain). Its devices are added with the values the rack's macros
  give them, followed by a Utility for the chain's volume when it is not 0 dB. At the
  ends of a macro's range the value is exact; between them Live does not document the
  law: a gain Live keeps as a linear factor is taken as moving evenly in dB, a frequency
  evenly in octaves, any other value evenly in Live's units, and the summary says so. A chain volume set by a macro
  is known only at the fader's ends and at its 0 dB point (0.85 of the fader, as in
  Live's Object Model); anywhere else it plays at 0 dB, and the summary says so. A rack
  whose chains play mixed (a Dry/Wet macro between its ends), or whose chain holds a
  device SeqBeat has no effect for, is left out whole. A rack switched off adds nothing.
- An effect that would make a chain longer than 8 effects is left out, and the summary
  says which.
- Sample paths are looked up next to the set first, then at the absolute path the set
  stores.
- A long file streamed from disk gets a head where its clip starts (and loops back
  to), so a clip launched in the middle of a file does not wait for the disk.
- When it is done, the import says what it kept and left out.

Measured on a 170 BPM set from Live 12.3.5 (13 tracks, 2 returns, 266 scenes, 914
clips, 12.8 GB of samples on a NAS):
- Import time: 3 to 28 s across runs, of which 0.2 s parses the set; the rest loads 276
  samples (64 in memory, 212 streamed).
- Memory: 394 to 455 MB after the import across runs.
- Beats mode: 234 clips (139 on a grid, 95 at attacks), 57 of them off the set tempo;
  51 of those play sliced, the other 6 have no readable sample. The first scan of the
  212 long files, which finds their attacks, took 368 s in the background; it is
  cached after that.
- Complex mode: 338 clips, 115 of them off the set tempo and time-stretched; the one
  clip in Re-Pitch mode off the tempo is re-pitched.
- Eight scenes played with no audio missing from the disk: four busy ones, and the two
  with the most Beats-mode and the two with the most Complex-mode clips off the tempo.
- Memory after playing them with the waveform cache filled: 550 to 566 MB in five runs
  with the browser shown, 560 and 561 MB in two with it hidden (with the build before
  the current browser: 561 and 562 MB, and 544 and 546 MB without Complex mode).
- The import saved as a SeqBeat project reopens identical.

**Beats mode.** A clip imported in Live's Beats warp mode is cut into slices, on Live's
Preserve grid (1 bar to 1/32) or at the file's attacks, and each slice plays at the
file's own speed from its own start: at another tempo the beats land on the clip's grid
with their attack and pitch. Slices crossfade over 128 output frames (2.7 ms at 48 kHz)
and an attack's slice starts that long, plus 1.5 ms, before it, so the crossfade is
over when the attack comes. When the clip is slower than its file a slice runs out of
audio before the next one starts: with Live's Transient Loop Mode off it fades out,
forward loops its second half, back-and-forth plays that half backwards and forwards.
The attacks of a short file are found when it loads; those of a long one by the
background scan, kept with its waveform in the cache. In the engine tests every hit of
ten 30-second synthetic drum loops (1147 kicks, snares and hats over a pad) is found,
with no extra one, at most 1.3 ms late and 1.7 ms early; a pad with 6 dB of tremolo and
noise at -70 dB give none.

**Complex mode.** A clip imported in Live's Complex warp mode is time-stretched to its
warp markers when it runs off its file's tempo, so it keeps its pitch; within 0.05% of
the tempo it plays the file directly. The stretch is a phase vocoder: frames of 4096
file frames (93 ms at 44.1 kHz), four overlapping, with the phases of each spectrum's
peaks carried forward and the bins around a peak locked to it; the phases come from the
sum of the two channels and turn both, so the stereo image stays the file's. At each of
the file's attacks (found as for Beats mode) a frame is placed so that the attack lands
where the warp puts it, with the file's own phases; the frames before it stop there and
the frames after it start there, so the attack is not smeared. Across a loop point the
frames read the end of the loop and then its start, as the clip plays them. Frames are
made ahead from the file, so the stretch adds no latency. In the engine tests:
- a tone at 0.5 to 1.66 times its file's speed keeps its pitch to 0.001 cent, within
  -118 to -125 dB; a three-note chord within -59 to -61 dB; a different tone on each
  channel stays on its channel (-84 and -87 dB);
- clicks land within 0.05 ms of their beat, with at most -37 dB of pre-echo in the 20 ms
  before;
- a chord under the clicks stays within -61 dB of itself from 80 ms after a click to
  60 ms before the next; next to each click its level moves by up to 3 dB;
- at the file's own speed, forced through the stretch, the file comes back within
  -138 dB; a streamed file with a slow disk plays exactly like the same file in memory.

Sixteen stretched clips use 4% of one core of an M4 Pro from memory and 13% for a
44.1 kHz file streamed to a 48 kHz engine (the slowest 512-frame callback took 25% of
its period).

**Undo.** Cmd-Z and Cmd-Shift-Z undo and redo every change to the project: tempo, loop,
scenes, tracks, return tracks, sends, mixer, devices and their parameters, clips, notes
and arrangement moves.
A deleted track or device comes back with its Audio Unit state. Knob and fader drags,
and typing a name, count as one step. Changes made inside a plugin's own window are not
part of the project history. In a text field, Cmd-Z undoes the typing.

**Unsaved changes.** The window's close button shows a dot while there are unsaved
changes. Quit, New and Open ask whether to save them. Every 60 seconds unsaved changes
are written to `~/Library/Application Support/seqbeat/Autosave`; if SeqBeat does not
quit normally, the next launch offers to recover them. A normal quit removes the autosave.

**Keys.** Space plays and stops (stop twice returns to the start), Tab switches
views, Cmd-F focuses the browser search (opening the browser if hidden), Cmd-J jumps to a scene, Cmd-Shift-T new MIDI track, Cmd-Option-T new audio track, Cmd-Option-Shift-T new
return track, Cmd-Option-B shows or hides the browser, Cmd-Option-M the mixer, Cmd-Option-S the sends,
Cmd-Option-D folds or opens the clip and device panel, Cmd-Shift-M toggles MIDI Map Mode (Delete/Backspace clears the armed mapping), Cmd-Shift-I
imports a Live set. Double-click the BPM display to type an exact tempo; Esc cancels an
inline BPM edit or track rename.

## Tools

`python3 -I scripts/als_probe.py SET.als [--json out.json]` reads an Ableton Live set and
reports its tracks, devices, scenes, clips, samples (found, size, length) and warping,
against SeqBeat's current limits. It only reads the set and stats the sample files.

## License

SeqBeat is licensed under the [PolyForm Noncommercial License 1.0.0](LICENSE), the
same as mixi. Contributions are covered by the [CLA](CLA.md); see
[CONTRIBUTING.md](CONTRIBUTING.md). The Rust crates linked into the app are listed with
their licences in [THIRD_PARTY_LICENSES.txt](THIRD_PARTY_LICENSES.txt), which the app
bundle also carries in `Contents/Resources`. Audio Units that SeqBeat hosts, such as
OldSchoolBox, are separate programs under their own licences.

## Limits

- Live set import: Live's devices other than the twelve above, its instruments other
  than OldSchoolBox, MIDI effects and plugins are left out (the import lists them),
  and so are racks that play their chains mixed or hold such a device.
  Warped clips in Tones, Texture and Complex Pro are re-pitched rather than
  time-stretched; clip transposition (`PitchCoarse`/`PitchFine`) is applied on unwarped
  and re-pitched clips and ignored on Beats/Complex clips. Complex mode uses the attacks
  SeqBeat finds, not Live's, and leaves an error of its own next to each attack (see
  above). Beats mode finds its
  own attacks (they differ from Live's), crossfades forward slice loops over 128 frames
  without searching for zero crossings, and ignores Live's Transient Envelope. Only the Session view is read; the Arrangement is not. Launch modes other
  than Trigger are not played. Session Follow Actions (None, Next, Previous, First, Stop)
  can be configured per clip from its context menu and are saved with the project. Track colours approximate Live's
  palette. Samples in Ableton's protected pack format (AIFF-C "Ableton Content") play
  only in Live: export them from Live to WAV first.

- Audio Units only (AUv2 hosting); VST3 is planned.
- Warped audio clips (`Complex`, `Beats`, `Re-Pitch`) and `Fit` clips follow live tempo
  changes while playing, and unwarped clips stay continuous at their original speed
  across BPM jumps. Only clips imported in Complex mode are time-stretched: "Fit"
  changes pitch with speed.
- Arrangement clips can be trimmed from both the left and right edges (left-trimming an
  audio clip advances its region start offset).
- CoreAudio output device or sample rate changes are detected and flagged in orange in
  the transport bar; clicking the indicator reopens the audio engine at the new rate and
  reloads the current project in place.
- A clip re-pitched more than 8 times faster than its file aliases: the filter stops
  narrowing at 8x.
- Delay compensation covers the audio; the track meters and the session clips'
  progress show the engine's position, a few ms ahead of what is heard.
- Returns can be switched between Post-fader and Pre-fader in the Session mixer, and
  each return can send forward to later returns (preventing feedback loops). Return tracks appear
  in the Arrangement view's bottom strip for quick mute and effect editing (no timeline lanes).
