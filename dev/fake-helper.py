#!/usr/bin/env python3
"""Pretend to be aura-helper: 30 fps frames with moving bands and a beat every 0.5 s,
using real colours the helper produced for the last album (flow mode)."""
import json, math, sys, time

base = [[0.275, 0.338, 0.473], [0.285, 0.296, 0.434], [0.29, 0.255, 0.395], [0.252, 0.302, 0.401], [0.197, 0.347, 0.405]]
peak = [[0.381, 0.396, 0.634], [0.408, 0.347, 0.578], [0.28, 0.347, 0.571], [0.191, 0.407, 0.542], [0.248, 0.45, 0.55]]
t0 = time.time()
while True:
    t = time.time() - t0
    beat_age = t % 0.5
    bands = [max(0.0, 0.85 * math.sin(t * (2.0 + b * 0.7) + b)) ** 1.5 for b in range(8)]
    bands[0] = 0.85 * math.exp(-beat_age / 0.15)  # kick on every beat
    song = int(t // 6)  # a "new song" every 6 s, with its colours rotated
    variants = [lambda stops: stops,                                    # as is
                lambda stops: stops[::-1],                              # mirrored
                lambda stops: [[c[2], c[0], c[1]] for c in stops]]     # colour channels rotated
    vary = variants[song % 3]
    frame_base, frame_peak = vary(base), vary(peak)
    frame = {"song": song, "on": True, "op": 0.9, "p": math.exp(-beat_age / 0.35), "bands": bands,
             "rip": [beat_age, beat_age + 0.5], "ra": 0.75,
             "lift": 0.5 + 0.5 * math.sin(t / 3), "base": frame_base, "peak": frame_peak}
    sys.stdout.write(json.dumps(frame) + "\n")
    sys.stdout.flush()
    time.sleep(1 / 30)
