// C interface of the seqbeat Rust engine (engine/src/ffi.rs). Keep the two in sync:
// the app checks the struct sizes against sb_*_size() at startup.
// All functions must be called from one thread (the main thread), except the
// sb_streamer_* functions, which belong to one other thread: the disk reader.
// Time is in ticks: SB_PPQ per quarter note.

#ifndef SEQBEAT_H
#define SEQBEAT_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#define SB_MAX_TRACKS 16
#define SB_MASTER 16
#define SB_MAX_RETURNS 8
#define SB_RETURN0 17 // bus of the first return track; returns are buses 17..24
#define SB_NUM_BUSES 25
#define SB_MAX_SCENES 512
#define SB_MAX_SLOTS 768 // 512 session slots, then 256 arrangement pool slots
#define SB_MAX_FX 8
#define SB_MAX_MIDI_FX 4
#define SB_PPQ 960
#define SB_STEP_TICKS 240
#define SB_BAR_TICKS 3840

typedef struct SBEngine SBEngine;

typedef struct {
    double song_pos; // ticks
    float cpu_load;
    float cpu_peak;
    uint32_t sample_rate;
    uint32_t buffer_frames;
    uint32_t requested_frames;
    uint8_t playing;
    uint8_t _pad[3];
    uint64_t callbacks;
    uint64_t overruns;
    uint64_t nonfinite;
    uint64_t dropped_events;
    uint64_t stream_misses; // frames of streamed audio that were not read in time
    float master_in_peak;   // loudest master bus sample before its fader, since the reset
    float limiter_min_gain; // lowest master limiter gain since the reset, 1 when it did not act
    uint64_t limited_frames; // output frames the master limiter turned down by more than 0.1 dB
    uint64_t device_errors;  // errors the audio device reported (macOS: I/O thread overloads)
    float limiter_meter;     // lowest master limiter gain since the last read (read resets it)
    uint32_t limiter_latency_frames; // the limiter's lookahead (plus its true-peak detector's delay)
    uint64_t limiter_safety; // samples the limiter's last-resort instant cut acted on (should be 0)
    double heard_pos;        // song position being heard: less the output latency while playing
    uint32_t output_latency_frames; // how late the output is in all: delay compensation, master, limiter
    uint8_t pdc_clamped;     // a delay compensation was cut to its maximum (16384 frames)
    uint8_t _pad2[3];
} SBState;

// Master limiter: lookahead in ms (1.5 to 6), release in ms, ceiling and input gain in dB,
// true_peak: limit the peak between samples (adds the detector delay) or the sample peak.
void sb_set_limiter(SBEngine *e, float lookahead_ms, float release_ms, float ceiling_db, float gain_db, bool true_peak);
// Starts master_in_peak, limiter_min_gain and limited_frames over.
void sb_reset_master_stats(SBEngine *e);

typedef struct {
    int32_t playing_slot; // -1 none
    int32_t queued_slot;  // -1 none, -2 stop queued
    int32_t clip_tick;    // -1 none
    uint8_t follows_arr;
    uint8_t _pad[3];
    float peak_l;
    float peak_r;
} SBTrackState;

typedef struct {
    const char *name;
    uint8_t is_instrument;
    uint8_t is_midi; // a MIDI effect: it goes before a MIDI track's instrument
    uint8_t _pad[2];
    uint32_t param_count;
    uint32_t lane_count;
} SBDeviceInfo;

typedef struct {
    const char *name;
    const char *group;
    float min;
    float max;
    float def;
    uint32_t unit; // 0 none 1 % 2 dB 3 Hz 4 ms 5 s 6 steps 7 ratio 8 choice 9 bits 10 factor 11 semitones 12 count 13 degrees
    uint8_t log;
    uint8_t _pad[3];
    uint32_t choice_count;
} SBParamInfo;

typedef struct {
    uint32_t start;
    uint32_t len;
    uint8_t pitch;
    uint8_t vel;
    uint8_t _pad[2];
} SBNote;

// Lifecycle and state
SBEngine *sb_engine_new(uint32_t buffer_frames, char *err, size_t err_len);
void sb_engine_free(SBEngine *e);
size_t sb_state_size(void);
size_t sb_track_state_size(void);
size_t sb_device_info_size(void);
size_t sb_param_info_size(void);
bool sb_engine_get_state(SBEngine *e, SBState *out);
bool sb_engine_get_track_state(SBEngine *e, uint32_t bus, SBTrackState *out);
const char *sb_version(void);

// Transport and session
bool sb_play(SBEngine *e);
bool sb_stop(SBEngine *e);
bool sb_set_bpm(SBEngine *e, float bpm);
bool sb_set_quantization(SBEngine *e, uint32_t ticks);
bool sb_set_nudge(SBEngine *e, float nudge);
bool sb_panic(SBEngine *e);
bool sb_set_freeze(SBEngine *e, bool on, float bars);
bool sb_set_follow_action(SBEngine *e, uint32_t track, uint32_t slot, uint32_t action, uint32_t after_ticks);
bool sb_locate(SBEngine *e, uint32_t tick);
bool sb_set_loop(SBEngine *e, bool on, uint32_t start, uint32_t end);
bool sb_launch(SBEngine *e, uint32_t track, uint32_t slot);
bool sb_stop_track(SBEngine *e, uint32_t track);
bool sb_launch_scene(SBEngine *e, uint32_t scene);
bool sb_stop_all(SBEngine *e);
bool sb_back_to_arrangement(SBEngine *e);

// Clips and arrangement
bool sb_clip_set(SBEngine *e, uint32_t track, uint32_t slot, uint32_t len_ticks, const SBNote *notes, uint32_t count);
typedef struct SBSample SBSample;
SBSample *sb_sample_new(const float *l, const float *r, uint32_t frames);
void sb_sample_free(SBSample *s);
uint32_t sb_sample_frames(const SBSample *s);
// Where an audio clip plays in its file, in clip ticks: a launch starts at `start` and
// plays to the clip length, then goes back to `loop_start`, or ends the clip and stops
// its track when `one_shot`. `warp` holds `warp_count` pairs (clip tick, seconds into
// the file) the file follows, re-pitched; with none the file plays at its own speed
// from clip tick 0. A null region plays from the clip start and loops the whole clip.
typedef struct SBRegion {
    uint32_t start;
    uint32_t loop_start;
    bool one_shot;
    const double *warp;
    uint32_t warp_count;
    // Beats mode: slice_count pairs (clip tick, seconds into the file), each slice
    // played at the file's own speed; slice_loop 0 off, 1 forward, 2 back and forth.
    const double *slices;
    uint32_t slice_count;
    uint8_t slice_loop;
    // Complex mode: the file is time-stretched to the warp instead of re-pitched (needs
    // warp markers and no slices); its phases start again at the `attack_count` seconds
    // into the file in `attacks`.
    bool stretch;
    const double *attacks;
    uint32_t attack_count;
} SBRegion;

bool sb_clip_set_audio(SBEngine *e, uint32_t track, uint32_t slot, uint32_t len_ticks, const SBSample *sample, float gain, bool fit, const SBRegion *region);

// Disk streaming: long files keep only a decoded head in memory; the reader thread
// fills windows that follow the play position.
typedef struct SBStreamSource SBStreamSource;
typedef struct SBStreamer SBStreamer;
typedef struct {
    uint32_t window;
    uint32_t frames;
    uint64_t source;
    uint64_t start; // file frame
} SBStreamRequest;

SBStreamSource *sb_stream_source_new(SBEngine *e, uint64_t frames, double rate, uint64_t head_start,
                                     const float *l, const float *r, uint32_t head_frames, bool as_i16);
void sb_stream_source_free(SBStreamSource *s);
uint64_t sb_stream_source_id(const SBStreamSource *s);
uint64_t sb_stream_source_head_bytes(const SBStreamSource *s);
bool sb_clip_set_stream(SBEngine *e, uint32_t track, uint32_t slot, uint32_t len_ticks, const SBStreamSource *source, float gain, bool fit, const SBRegion *region);

SBStreamer *sb_streamer(SBEngine *e);
void sb_streamer_free(SBStreamer *s);
size_t sb_stream_request_size(void);
/* Frames a read between frames reaches on either side: a stream head starts this many
   frames before the first frame its clip plays. */
uint32_t sb_interp_reach(void);
// File frames a clip in Complex mode reads before where it starts (a stream head holds them).
uint32_t sb_stretch_reach(void);
/* Output frames over which one beats-mode slice hands over to the next. */
double sb_slice_fade_frames(void);

/* Attacks of a file fed in chunks of any size (r null for mono), for beats mode. */
typedef struct SBOnsets SBOnsets;
SBOnsets *sb_onsets_new(double rate);
void sb_onsets_push(SBOnsets *o, const float *l, const float *r, uint32_t n);
uint32_t sb_onsets_finish(SBOnsets *o);
uint32_t sb_onsets_get(const SBOnsets *o, double *out, uint32_t cap);
void sb_onsets_free(SBOnsets *o);
/* Most an attack is placed after it starts: slices start this long, plus their fade, before it. */
double sb_onset_late_seconds(void);
uint64_t sb_streamer_window_bytes(const SBStreamer *s);
bool sb_streamer_next(const SBStreamer *s, SBStreamRequest *out);
bool sb_streamer_write(const SBStreamer *s, const SBStreamRequest *req, const float *l, const float *r, uint32_t frames);
bool sb_clip_delete(SBEngine *e, uint32_t track, uint32_t slot);
bool sb_set_midi_channel(SBEngine *e, uint32_t track, uint32_t channel);
bool sb_arr_clear(SBEngine *e, uint32_t track);
bool sb_arr_add(SBEngine *e, uint32_t track, uint32_t start, uint32_t len, uint32_t slot);

// Mixer
bool sb_set_volume(SBEngine *e, uint32_t bus, float gain);
bool sb_set_pan(SBEngine *e, uint32_t bus, float pan);
bool sb_set_mute(SBEngine *e, uint32_t bus, bool mute);
bool sb_set_solo(SBEngine *e, uint32_t track, bool solo);
bool sb_set_send(SBEngine *e, uint32_t track, uint32_t ret, float gain);
bool sb_set_return_pre_fader(SBEngine *e, uint32_t ret, bool pre); // post-fader, linear 0..1
bool sb_set_cue_out(SBEngine *e, bool on); // Solo-as-Cue routing to outputs 3-4
bool sb_reset_track(SBEngine *e, uint32_t bus);
bool sb_reset_all(SBEngine *e);

// Built-in devices
bool sb_set_instrument(SBEngine *e, uint32_t track, int32_t kind);
bool sb_insert_fx(SBEngine *e, uint32_t bus, uint32_t index, uint32_t kind);
bool sb_remove_fx(SBEngine *e, uint32_t bus, uint32_t index);
bool sb_move_fx(SBEngine *e, uint32_t bus, uint32_t from, uint32_t to);
// MIDI effects of a track (at most 4), before its instrument.
bool sb_insert_midi_fx(SBEngine *e, uint32_t track, uint32_t index, uint32_t kind);
bool sb_remove_midi_fx(SBEngine *e, uint32_t track, uint32_t index);
bool sb_move_midi_fx(SBEngine *e, uint32_t track, uint32_t from, uint32_t to);
// slot: -1 the instrument, 0.. the effects, -2 - i the MIDI effect i.
bool sb_set_device_on(SBEngine *e, uint32_t bus, int32_t slot, bool on);
bool sb_set_param(SBEngine *e, uint32_t bus, int32_t slot, uint32_t param, float value);
uint32_t sb_device_kind_count(void);
bool sb_device_kind_info(uint32_t kind, SBDeviceInfo *out);
bool sb_param_info(uint32_t kind, uint32_t index, SBParamInfo *out);
const char *sb_param_choice(uint32_t kind, uint32_t index, uint32_t choice);
const char *sb_lane_name(uint32_t kind, uint32_t lane);
int32_t sb_lane_pitch(uint32_t kind, uint32_t lane);

// Audio Unit plugins. On success *unit_out receives the AudioComponentInstance.
bool sb_set_instrument_plugin(SBEngine *e, uint32_t track, uint32_t type, uint32_t subtype, uint32_t manufacturer,
                              void **unit_out, char *err, size_t err_len);
bool sb_insert_plugin(SBEngine *e, uint32_t bus, uint32_t index, uint32_t type, uint32_t subtype,
                      uint32_t manufacturer, void **unit_out, char *err, size_t err_len);

#endif
