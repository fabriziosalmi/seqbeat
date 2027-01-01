#!/usr/bin/env python3
"""Runs the app's self tests and turns their state.json into a pass or a fail.

The app always quits with status 0 after a self test: the verdict is only in the
state.json it writes. This script launches build/SeqBeat.app once per mode, with a
timeout, then checks each expected key. A missing state.json (crash, hang, timeout)
is a failure. Exit status: 0 when every mode passed, 1 otherwise.

Usage: python3 -I scripts/selftest.py [mode ...]   (default: every mode below)
"""

import json
import os
import shutil
import subprocess
import sys
import tempfile
import time

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
APP = os.path.join(ROOT, "build", "SeqBeat.app", "Contents", "MacOS", "seqbeat")
TIMEOUT_S = 240

NONE = "none"


def positive(v):
    return isinstance(v, (int, float)) and not isinstance(v, bool) and v > 0


def at_least(n):
    def check(v):
        return isinstance(v, int) and not isinstance(v, bool) and v >= n
    check.__name__ = f">= {n}"
    return check


positive.__name__ = "> 0"

# Each mode: key -> expected value, or a function that returns True when the value is
# right. Keys listed in ABSENT must not be in state.json (they carry an error).
MODES = {
    "livemap": {
        "expect": {"passed": True, "failures": [], "count": at_least(57)},
        "absent": [],
    },
    "undo": {
        "expect": {
            "errors": NONE,
            "steps": at_least(50),
            "changed": True,
            "dirty_after_reset": False,
            "dirty_after_edits": True,
            "undo_extra_steps": False,
            "dirty_after_undo_all": False,
            "redo_extra_steps": False,
            "undo_mismatch": [],
            "redo_mismatch": [],
            "second_undo_all_matches_start": True,
            "meters_match": True,
            "limiter_reopened_matches": True,
            "limiter_latency_after_reopen": positive,
            "limiter_in_file": True,
            "format6_limiter_default": True,
            "format7_without_truepeak_opens": True,
            "dirty": {
                "after_change": True,
                "window_edited_after_change": True,
                "after_save": False,
                "window_edited_after_save": False,
                "after_change_2": True,
                "after_undo_to_save": False,
                "after_undo_past_save": True,
                "after_redo_to_save": False,
                "after_new_branch": True,
                "after_undo_new_branch": False,
            },
            "autosave_written": True,
            "recovered_matches": True,
            "recovered_file": "undo_test.seqbeat",
            "recovered_dirty": True,
            "autosave_removed_when_clean": True,
        },
        "absent": ["limiter_file_error", "recover_error"],
    },
    "midifx": {
        "expect": {
            "browser_section_title": "MIDI Effects",
            "browser_audio_has_midi": False,
            "audio_track_refused": True,
            "four_added": True,
            "fifth_refused": True,
            "audio_fx_untouched": True,
            "velocity_added_after_remove": True,
            "errors_after_edits": NONE,
            "overruns_during_play": 0,
            "nonfinite_during_play": 0,
            "callbacks_during_play": positive,
            "roundtrip_identical": True,
            "reopened_chain_matches": True,
            "reopen_error": NONE,
            "format5_opens": True,
            "format5_error": NONE,
        },
        "absent": ["setup_error"],
    },
}


def compare(key, want, got, problems):
    if callable(want):
        if not want(got):
            problems.append(f"{key}: got {got!r}, want {want.__name__}")
    elif isinstance(want, dict):
        if not isinstance(got, dict):
            problems.append(f"{key}: got {got!r}, want an object")
            return
        for k, w in want.items():
            compare(f"{key}.{k}", w, got.get(k, "<missing>"), problems)
    elif got != want or type(got) is not type(want):
        problems.append(f"{key}: got {got!r}, want {want!r}")


def check(mode, state):
    spec = MODES[mode]
    problems = []
    for key, want in spec["expect"].items():
        if key not in state:
            problems.append(f"{key}: missing")
            continue
        compare(key, want, state[key], problems)
    for key in spec["absent"]:
        if key in state:
            problems.append(f"{key}: present ({state[key]!r})")
    return problems


def run(mode, keep):
    out = tempfile.mkdtemp(prefix=f"seqbeat-selftest-{mode}-")
    env = dict(os.environ, SEQBEAT_SELFTEST=out, SEQBEAT_SELFTEST_MODE=mode)
    start = time.monotonic()
    try:
        proc = subprocess.run([APP], env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                              timeout=TIMEOUT_S)
        status = f"exit {proc.returncode}"
        output = proc.stdout.decode(errors="replace")
    except subprocess.TimeoutExpired as e:
        status = f"timeout after {TIMEOUT_S} s"
        output = (e.stdout or b"").decode(errors="replace")
    secs = time.monotonic() - start
    path = os.path.join(out, "state.json")
    if not os.path.exists(path):
        problems = [f"no state.json ({status})"]
    else:
        try:
            with open(path) as f:
                state = json.load(f)
        except ValueError as e:
            problems = [f"state.json does not parse: {e}"]
        else:
            problems = check(mode, state)
    verdict = "PASS" if not problems else "FAIL"
    print(f"{verdict} {mode} ({secs:.0f} s, {status}, {len(MODES[mode]['expect'])} keys)")
    for p in problems:
        print(f"  {p}")
    if problems:
        tail = output.strip().splitlines()[-20:]
        if tail:
            print("  app output (last lines):")
            for line in tail:
                print(f"    {line}")
        print(f"  results kept in {out}")
    elif not keep:
        shutil.rmtree(out, ignore_errors=True)
    return not problems


def main(argv):
    modes = argv or list(MODES)
    unknown = [m for m in modes if m not in MODES]
    if unknown:
        print(f"unknown mode(s): {', '.join(unknown)}; known: {', '.join(MODES)}")
        return 2
    if not os.access(APP, os.X_OK):
        print(f"no app at {APP}: run make app first")
        return 2
    keep = os.environ.get("SEQBEAT_SELFTEST_KEEP") == "1"
    results = [run(m, keep) for m in modes]
    print(f"{sum(results)} of {len(results)} self tests passed")
    return 0 if all(results) else 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
