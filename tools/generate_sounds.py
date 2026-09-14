#!/usr/bin/env python3
"""Synthesises ChessMate's sound effects.

The sounds are generated rather than licensed so the repository carries no
third-party audio, which keeps the licensing question in ADR 0005 about code
only. Run this to regenerate app/assets/sounds; the results are committed so a
normal build needs no Python.

A piece landing on a board is a short broadband transient with a low-frequency
body that decays fast. That is what these approximate: a noise burst shaped by a
steep envelope, plus a decaying sine for the "thock".

One constraint decides where the energy goes: a phone speaker reproduces
almost nothing below about 500 Hz. The first move sound was a 180 Hz tone,
which is a perfectly good landing on studio monitors and silence on a handset.
So the move and capture are built around a resonant "knock" in the 1-2 kHz
band, where every phone is loud, with the low body underneath for devices
that can render it.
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


def bandpass(samples, centre_hz, q):
    """A two-pole resonant band-pass: what turns white noise into a knock."""
    w0 = 2 * math.pi * centre_hz / RATE
    alpha = math.sin(w0) / (2 * q)
    b0, b2 = alpha, -alpha
    a0, a1, a2 = 1 + alpha, -2 * math.cos(w0), 1 - alpha
    out = []
    x1 = x2 = y1 = y2 = 0.0
    for x in samples:
        y = (b0 * x + b2 * x2 - a1 * y1 - a2 * y2) / a0
        out.append(y)
        x2, x1 = x1, x
        y2, y1 = y1, y
    return out


def knock(duration, knock_hz, knock_q, knock_decay, body_hz, body_decay, knock_mix, peak):
    """A wooden knock: a resonant noise burst over a short low body.

    The burst carries the sound on a phone; the body is what makes it feel
    like an object rather than a click. Normalised to `peak` so the clips sit
    at a known level relative to each other regardless of how the mix sums.
    """
    total = int(duration * RATE)
    rng = random.Random(11)  # fixed seed: regenerating must not churn the files
    burst = [rng.uniform(-1.0, 1.0) * envelope(i, total, attack=0.001, decay=knock_decay) for i in range(total)]
    burst = bandpass(burst, knock_hz, knock_q)
    # The filter keeps only a sliver of the noise's energy, so without this
    # the burst is a whisper under the body and the mix is bass again.
    burst_peak = max(abs(v) for v in burst)
    burst = [v / burst_peak for v in burst]
    mixed = []
    for i in range(total):
        t = i / RATE
        body = (math.sin(2 * math.pi * body_hz * t) + 0.4 * math.sin(2 * math.pi * 2 * body_hz * t)) / 1.4
        body *= envelope(i, total, attack=0.002, decay=body_decay)
        mixed.append(knock_mix * burst[i] + (1.0 - knock_mix) * body)
    scale = peak / max(abs(v) for v in mixed)
    samples = array.array("h")
    for v in mixed:
        samples.append(int(max(-1.0, min(1.0, v * scale)) * 32767))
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


# A move: a light wooden knock. The resonance sits at 1.8 kHz because that is
# where a phone speaker is loudest; the 330 Hz body is for devices that can
# reproduce it.
write("move.wav", knock(0.13, knock_hz=1800, knock_q=6.0, knock_decay=0.028,
                        body_hz=330, body_decay=0.06, knock_mix=0.7, peak=0.9))

# A capture: the same knock, lower, heavier and longer, so it does not feel
# like a move with the volume up.
write("capture.wav", knock(0.17, knock_hz=1200, knock_q=4.5, knock_decay=0.04,
                           body_hz=200, body_decay=0.09, knock_mix=0.55, peak=0.95))

# Check: a two-note rising alert, clearly not a piece landing.
write("check.wav", chord(0.28, [660, 990], decay=0.16))

# Checkmate: a fuller, longer chord so the end of a game feels like an event.
write("game_end.wav", chord(0.55, [392, 523, 659], decay=0.4))

# Illegal move: a short, dull thud with a downward sweep.
write("illegal.wav", render(0.10, body_hz=150, noise_level=0.5, decay=0.05, sweep=-4.0))
