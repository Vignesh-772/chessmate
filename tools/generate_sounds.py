#!/usr/bin/env python3
"""Synthesises ChessMate's sound effects.

The sounds are generated rather than licensed so the repository carries no
third-party audio, which keeps the licensing question in ADR 0005 about code
only. Run this to regenerate app/assets/sounds; the results are committed so a
normal build needs no Python.

A piece landing on a board is a short broadband transient with a low-frequency
body that decays fast. That is what these approximate: a noise burst shaped by a
steep envelope, plus a decaying sine for the "thock".
"""

import array
import math
import os
import random
import struct
import wave

RATE = 44100
AMPLITUDE = 22000


def envelope(i, total, attack=0.002, decay=None):
    """Fast attack, exponential decay — the shape of something being struck."""
    decay = decay if decay is not None else total / RATE
    t = i / RATE
    attack_samples = max(1, int(attack * RATE))
    if i < attack_samples:
        return i / attack_samples
    return math.exp(-4.0 * (t - attack) / decay)


def render(duration, body_hz, noise_level, decay, sweep=0.0):
    total = int(duration * RATE)
    samples = array.array("h")
    rng = random.Random(7)  # fixed seed: regenerating must not churn the files
    for i in range(total):
        t = i / RATE
        hz = body_hz * (1.0 + sweep * t)
        body = math.sin(2 * math.pi * hz * t)
        noise = rng.uniform(-1.0, 1.0) * noise_level
        value = (body * (1.0 - noise_level) + noise) * envelope(i, total, decay=decay)
        samples.append(int(max(-1.0, min(1.0, value)) * AMPLITUDE))
    return samples


def chord(duration, frequencies, decay):
    total = int(duration * RATE)
    samples = array.array("h")
    for i in range(total):
        t = i / RATE
        value = sum(math.sin(2 * math.pi * hz * t) for hz in frequencies) / len(frequencies)
        samples.append(int(value * envelope(i, total, decay=decay) * AMPLITUDE))
    return samples


def write(name, samples):
    path = os.path.join(os.path.dirname(__file__), "..", "app", "assets", "sounds", name)
    with wave.open(os.path.abspath(path), "wb") as out:
        out.setnchannels(1)
        out.setsampwidth(2)
        out.setframerate(RATE)
        out.writeframes(samples.tobytes())
    print(f"{name}: {len(samples) / RATE:.3f}s")


# A quiet move: soft, low, mostly body.
write("move.wav", render(0.09, body_hz=180, noise_level=0.35, decay=0.045))

# A capture: harder and lower, with more transient, so it does not feel like a
# quiet move with the volume up.
write("capture.wav", render(0.13, body_hz=110, noise_level=0.6, decay=0.06))

# Check: a two-note rising alert, clearly not a piece landing.
write("check.wav", chord(0.28, [660, 990], decay=0.16))

# Checkmate: a fuller, longer chord so the end of a game feels like an event.
write("game_end.wav", chord(0.55, [392, 523, 659], decay=0.4))

# Illegal move: a short, dull thud with a downward sweep.
write("illegal.wav", render(0.10, body_hz=150, noise_level=0.5, decay=0.05, sweep=-4.0))
