# Manuale Utente SeqBeat (IT)

SeqBeat e una workstation Session e Arrangement per macOS costruita su un engine audio Rust realtime-safe e una UI nativa SwiftUI + Metal.

## 1. Architettura e Limiti

- **Engine**: Rust (`engine/`), zero allocazioni e zero lock nel callback audio (verificato da `tests/rt_alloc.rs`).
- **Interfaccia**: SwiftUI + AppKit + timeline Metal (`app/`).
- **Limiti progetto**: 16 tracce, 8 return (A–H), 4 MIDI FX e 8 Audio FX per traccia, 512 scene, 256 clip arrangement per traccia.
- **Audio I/O**: output CoreAudio con hot-swap automatico di device/sample rate e **Cue Out 3–4 (Solo-as-Cue)** opzionale su schede >= 4 canali.

![Flusso del segnale](diagrams/signal-flow-it.svg)

## 2. Viste, Temi e Auto-Hide

Dal menu **View** puoi cambiare tema e densita dal vivo (impostazioni persistite in `UserDefaults`):

- **Theme / Skin**: `Dark Studio`, `High Contrast Stage`, `Classic Warm`, `Slate Blue`.
- **Knob Style**: `Arc`, `Filled Cap`, `Dot Ring`.
- **Strip Width**: `Compact` (84 pt), `Normal` (112 pt), `Wide` (136 pt).
- **Toggle Sezioni**:
  - `Browser` (`Cmd+Opt+B`)
  - `Mixer` (`Cmd+Opt+M`)
  - `Sends` (`Cmd+Opt+S`)
  - `Track I/O`, `Channel Pan`, `Channel Meters`, `Return Tracks`
  - `Arrangement Returns & Master`
  - `Clip and Device Panel` (`Cmd+Opt+D`)

Nascondendo `Track I/O`, `Channel Pan` o `Channel Meters`, il mixer si riduce automaticamente e restituisce spazio verticale alle clip Session.

## 3. Controlli e Input di Precisione

- **Knob**: trascina verticalmente (`Shift` fine). Doppio click sulla manopola per reset al default. Doppio click sul valore per inserire una percentuale (`0–100`).
- **Fader**: curva DAW a tratti (`-inf` a `+6 dB`, `0.0 dB` al 75%). Trascina verticalmente (`Shift` fine), doppio click per `0.0 dB`, click destro per valori rapidi (`0.0`, `-6`, `-12`, `-inf`).
- **Crossfader A/B**: fader orizzontale flat con tacca centrale, `Shift` fine, doppio click reset al centro (`0.5`).
- **Stati disabilitati/bloccati**: tutti i controlli rispettano `@Environment(\.isEnabled)`.

## 4. Mixer, Return e PDC

- Ogni traccia invia send post-fader o pre-fader verso i Return **A–H**.
- I Return supportano send return→return solo forward (`src < dst`), eliminando cicli di feedback.
- **Compensazione Latenza (PDC)**: percorsi diretti, tap pre-fader (`pdc_pre`), send post-fader e catene return→return (`ret_in`) arrivano tutti al Master allineati a `T + R` frame.
- La modalita Pre/Post, i send return→return e la quantizzazione globale sono salvati nel file progetto e coperti da Undo/Redo.

![PDC e catene Return](diagrams/pdc-returns-it.svg)

## 5. Follow Actions e Quantizzazione Globale

Le clip Session supportano Follow Actions eseguite dopo `followAfterTicks` (o alla lunghezza della clip se `0`):
- `None`, `Next`, `Previous`, `First`, `Stop`, `Any`, `Again`.

La quantizzazione globale (`None`, `1/4`, `1/2`, `1`, `2`, `4` battute) regola il lancio di clip e scene ed e salvata nel progetto.

## 6. Strumenti Live

- **Stage Overlay** (`Cmd+Shift+P`): telemetria ad alto contrasto (BPM, posizione, timer set, CPU, GR, latenza, stato audio) e lancio rapido scene.
- **Stage Lock** (`Cmd+L`): protegge da azioni distruttive su menu, header/slot Session, header Arrangement e scorciatoie da tastiera sul canvas.
- **Crossfader A/B**: cattura Snapshot A e B sui parametri mixer/device, morph continuo e ritorno istantaneo con `Drop A`.
- **Master Freeze**: buffer stereo da 16 secondi (copre 4 battute anche a 60 BPM) con crossfade click-free (~4 ms) in entrata e uscita.
- **Pre-Flight Check & Stage Bundle**: esporta progetto, sample e cache picchi/onset (`Peaks/*.peaks`) in un bundle portabile caricato correttamente su qualsiasi Mac.

## 7. MIDI Learn e Feedback

- Premi `Cmd+Shift+M` per attivare la modalita MIDI Map.
- Supporta Volume, Pan, Sends, Mute, Solo, Scene, parametri device, Crossfader, Drop A, Play, Stop, Stop All, Tap Tempo e Tempo Nudge.
- Feedback LED in uscita con throttling (`15 ms` per target) e guardia anti-loop.
- Le mappature MIDI sono undoable e salvate nel progetto.

## 8. Build e Verifica

```bash
make test    # Test unitari e di integrazione Rust (incl. rt_alloc)
make parity  # Benchmark offline 13 tracce + 2 return
make app     # Compila build/SeqBeat.app
make dmg     # Pacchettizza build/SeqBeat.dmg
```
