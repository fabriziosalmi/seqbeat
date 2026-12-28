#!/usr/bin/env python3
"""Reads an Ableton Live set (.als) and reports what seqbeat would need to play it.

Read-only: the set is decompressed in memory, sample files are only stat()ed, no audio is
opened. Usage:

    python3 -I scripts/als_probe.py SET.als [--json out.json]

The report covers tracks, devices and plugins, scenes and tempo, every session and
arrangement clip, the samples they use (found or missing, size, length, bytes per frame),
warping, and the gap to seqbeat's current limits.
"""

import argparse
import collections
import gzip
import json
import os
import sys
import xml.etree.ElementTree as ET

# seqbeat limits at the time of writing (app/Sources/SeqBeat/Model.swift, Audio.swift).
SEQBEAT = {"tracks": 16, "scenes": 16, "fx_per_track": 8, "sample_seconds": 60, "arr_clips_per_track": 48}

# Live's WarpMode values as Live writes them; names follow the Live manual's mode list.
WARP_MODES = {0: "Beats", 1: "Tones", 2: "Texture", 3: "Re-Pitch", 4: "Complex", 6: "Complex Pro"}
LAUNCH_MODES = {0: "Trigger", 1: "Gate", 2: "Toggle", 3: "Repeat"}


def val(e, path, default=None, cast=str):
    x = e.find(path) if path else e
    if x is None or x.get("Value") is None:
        return default
    v = x.get("Value")
    if cast is bool:
        return v == "true"
    try:
        return cast(v)
    except ValueError:
        return default


def device_list(track):
    out = []
    for d in track.findall("DeviceChain/DeviceChain/Devices/*"):
        name = d.tag
        if d.tag == "PluginDevice":
            info = d.find("PluginDesc/*")
            pname = ""
            if info is not None:
                pname = val(info, "PlugName", "") or val(info, "Name", "")
                name = f"{info.tag.replace('PluginInfo', '')}:{pname}"
        out.append(name)
    return out


def resolve(project_dir, sref):
    rel = val(sref, "FileRef/RelativePath", "")
    absolute = val(sref, "FileRef/Path", "")
    for cand in ([os.path.join(project_dir, rel)] if rel else []) + ([absolute] if absolute else []):
        if cand and os.path.isfile(cand):
            return cand, rel or absolute
    return None, rel or absolute


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("als")
    ap.add_argument("--json")
    a = ap.parse_args()
    project_dir = os.path.dirname(os.path.abspath(a.als))
    with gzip.open(a.als) as f:
        root = ET.parse(f).getroot()
    ls = root.find("LiveSet")
    rep = {"file": a.als, "creator": root.get("Creator"), "tracks": [], "returns": []}

    rep["tempo"] = val(ls, "MainTrack/DeviceChain/Mixer/Tempo/Manual", None, float)
    scenes = ls.findall("Scenes/Scene")
    rep["scenes"] = {
        "count": len(scenes),
        "named": sum(1 for s in scenes if val(s, "Name", "")),
        "with_tempo": sum(1 for s in scenes if val(s, "IsTempoEnabled", False, bool)),
        "tempos": sorted({val(s, "Tempo", None, float) for s in scenes if val(s, "IsTempoEnabled", False, bool)}),
    }

    samples = {}  # rel path -> info
    clips = []
    device_hist = collections.Counter()
    for t in ls.find("Tracks"):
        kind = t.tag
        name = val(t, "Name/EffectiveName", "")
        devs = device_list(t)
        device_hist.update(devs)
        mixer = t.find("DeviceChain/Mixer")
        info = {
            "kind": kind, "name": name, "devices": devs,
            "volume": val(mixer, "Volume/Manual", None, float) if mixer is not None else None,
            "pan": val(mixer, "Pan/Manual", None, float) if mixer is not None else None,
            "sends": [val(s, "Send/Manual", None, float) for s in t.findall("DeviceChain/Mixer/Sends/TrackSendHolder")],
            "group": val(t, "TrackGroupId", -1, int),
        }
        if kind == "ReturnTrack":
            rep["returns"].append(info)
            continue
        session = []
        for si, slot in enumerate(t.findall("DeviceChain/MainSequencer/ClipSlotList/ClipSlot")):
            for c in slot.findall("ClipSlot/Value/*"):
                session.append((si, c))
        arr = [(None, c) for c in t.findall("DeviceChain/MainSequencer/Sample/ArrangerAutomation/Events/*")]
        arr += [(None, c) for c in t.findall("DeviceChain/MainSequencer/ClipTimeable/ArrangerAutomation/Events/*")]
        info["session_clips"] = len(session)
        info["arrangement_clips"] = len(arr)
        info["scenes_used"] = max((si for si, _ in session), default=-1) + 1
        rep["tracks"].append(info)
        for si, c in session + arr:
            ci = {
                "track": name, "scene": si, "where": "session" if si is not None else "arrangement",
                "type": c.tag, "name": val(c, "Name", ""),
                "start": val(c, "CurrentStart", 0.0, float), "end": val(c, "CurrentEnd", 0.0, float),
                "loop_on": val(c, "Loop/LoopOn", False, bool),
                "loop_beats": (val(c, "Loop/LoopEnd", 0.0, float) - val(c, "Loop/LoopStart", 0.0, float)),
                "launch_mode": val(c, "LaunchMode", 0, int),
                "follow": val(c, "FollowAction/FollowActionEnabled", False, bool),
                "legato": val(c, "Legato", False, bool),
            }
            if c.tag == "AudioClip":
                sref = c.find("SampleRef")
                path, key = resolve(project_dir, sref)
                frames = val(sref, "DefaultDuration", 0, int)
                rate = val(sref, "DefaultSampleRate", 0, int)
                ci.update({
                    "sample": key, "warped": val(c, "IsWarped", False, bool), "warp_mode": val(c, "WarpMode", 0, int),
                    "warp_markers": len(c.findall("WarpMarkers/WarpMarker")),
                    "pitch": val(c, "PitchCoarse", 0.0, float) + val(c, "PitchFine", 0.0, float) / 100,
                    "volume": val(c, "SampleVolume", 1.0, float),
                    "seconds": frames / rate if rate else None,
                })
                if key not in samples:
                    size = os.path.getsize(path) if path else None
                    samples[key] = {
                        "found": path is not None, "bytes": size, "frames": frames, "rate": rate,
                        "seconds": frames / rate if rate else None,
                        "bytes_per_frame": round(size / frames, 2) if size and frames else None,
                        "ext": os.path.splitext(key)[1].lower(), "clips": 0,
                    }
                samples[key]["clips"] += 1
            elif c.tag == "MidiClip":
                notes = c.findall("Notes/KeyTracks/KeyTrack")
                pitches = [val(k, "MidiKey", 0, int) for k in notes]
                ci.update({"notes": len(c.findall("Notes/KeyTracks/KeyTrack/Notes/MidiNoteEvent")),
                           "pitches": sorted(set(pitches))})
            clips.append(ci)

    rep["device_histogram"] = dict(device_hist.most_common())
    rep["return_devices"] = [r["devices"] for r in rep["returns"]]
    audio = [c for c in clips if c["type"] == "AudioClip"]
    midi = [c for c in clips if c["type"] == "MidiClip"]
    sv = list(samples.values())
    found = [s for s in sv if s["found"]]
    secs = sorted(s["seconds"] or 0 for s in sv)

    def pct(p):
        return round(secs[min(len(secs) - 1, int(p * len(secs)))], 1) if secs else None

    # Float32 stereo at 48 kHz, the way seqbeat holds samples in memory today.
    ram_48k = sum((s["seconds"] or 0) * 48_000 * 2 * 4 for s in sv)
    rep["summary"] = {
        "tracks": collections.Counter(t["kind"] for t in rep["tracks"]),
        "return_tracks": len(rep["returns"]),
        "clips": {"audio": len(audio), "midi": len(midi),
                  "session": sum(1 for c in clips if c["where"] == "session"),
                  "arrangement": sum(1 for c in clips if c["where"] == "arrangement")},
        "samples": {
            "unique": len(sv), "found": len(found), "missing": len(sv) - len(found),
            "bytes_found": sum(s["bytes"] or 0 for s in found),
            "seconds_total": round(sum(s["seconds"] or 0 for s in sv)),
            "seconds_p50_p90_p99_max": [pct(0.5), pct(0.9), pct(0.99), pct(1.0)],
            "over_60s": sum(1 for s in sv if (s["seconds"] or 0) > 60),
            "over_300s": sum(1 for s in sv if (s["seconds"] or 0) > 300),
            "rates": dict(collections.Counter(s["rate"] for s in sv)),
            "formats": dict(collections.Counter(s["ext"] for s in sv)),
            "bytes_per_frame": dict(collections.Counter(s["bytes_per_frame"] and round(s["bytes_per_frame"]) for s in found)),
            "ram_if_all_decoded_float32_48k_gb": round(ram_48k / 1e9, 1),
        },
        "audio_clips": {
            "warped": sum(1 for c in audio if c["warped"]),
            "warp_modes": {WARP_MODES.get(k, str(k)): n for k, n in collections.Counter(c["warp_mode"] for c in audio if c["warped"]).items()},
            "with_more_than_2_markers": sum(1 for c in audio if c["warp_markers"] > 2),
            "pitched": sum(1 for c in audio if c["pitch"]),
            "loop_on": sum(1 for c in audio if c["loop_on"]),
        },
        "launch_modes": {LAUNCH_MODES.get(k, str(k)): n for k, n in collections.Counter(c["launch_mode"] for c in clips).items()},
        "follow_actions": sum(1 for c in clips if c["follow"]),
        "legato": sum(1 for c in clips if c["legato"]),
        "midi_pitches": sorted({p for c in midi for p in c["pitches"]}),
        "seqbeat_gaps": {
            "tracks": f"{len(rep['tracks'])} of {SEQBEAT['tracks']}",
            "scenes": f"{len(scenes)} vs {SEQBEAT['scenes']}",
            "fx_per_track_max": max((len(t["devices"]) for t in rep["tracks"]), default=0),
            "return_tracks": len(rep["returns"]),
            "samples_over_limit": sum(1 for s in sv if (s["seconds"] or 0) > SEQBEAT["sample_seconds"]),
            "warped_clips": sum(1 for c in audio if c["warped"]),
        },
    }
    rep["samples"] = samples
    rep["clips"] = clips
    if a.json:
        with open(a.json, "w") as f:
            json.dump(rep, f, indent=1, default=dict)
    out = {k: rep[k] for k in ("creator", "tempo", "scenes", "summary", "device_histogram", "return_devices")}
    out["tracks"] = [{k: t[k] for k in ("kind", "name", "devices", "session_clips", "arrangement_clips", "scenes_used")}
                     for t in rep["tracks"]]
    json.dump(out, sys.stdout, indent=1, default=dict)
    print()


if __name__ == "__main__":
    main()
