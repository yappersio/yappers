#!/usr/bin/env python3
"""Renders the soundboard's default pack: 14 short clips, original synthesis (CC0).

Python standard library only, fully deterministic (every noise source is a seeded
`random.Random`). Nothing is downloaded and no recording or third-party sample is used.

    python make_default_sounds.py [OUT_DIR]        # default: ./wav

writes `<key>.wav` (48 kHz, mono, PCM16, peak about -3 dBFS) for each catalog key of
`apps/desktop/src/features/soundboard/defaultPack.ts`. Turn them into the shipped Ogg Opus
files with the app's own clip encoder (loudness-normalised, faded, 48 kbps):

    cargo run -p hub-audio --example encode_default_sounds -- OUT_DIR \
        apps/desktop/src-tauri/assets/soundboard
"""
import math
import random
import struct
import sys
import wave
from pathlib import Path

SR = 48_000
TAU = 2.0 * math.pi


def n_samples(seconds):
    return int(round(seconds * SR))


def silence(seconds):
    return [0.0] * n_samples(seconds)


# ---------------------------------------------------------------- filters

class Biquad:
    """RBJ cookbook biquad, direct form I."""

    def __init__(self, kind, freq, q=0.707):
        w0 = TAU * min(freq, SR * 0.45) / SR
        alpha = math.sin(w0) / (2.0 * q)
        cw = math.cos(w0)
        if kind == "lp":
            b0, b1, b2 = (1 - cw) / 2, 1 - cw, (1 - cw) / 2
        elif kind == "hp":
            b0, b1, b2 = (1 + cw) / 2, -(1 + cw), (1 + cw) / 2
        elif kind == "bp":  # constant 0 dB peak gain
            b0, b1, b2 = alpha, 0.0, -alpha
        else:
            raise ValueError(kind)
        a0 = 1 + alpha
        self.b0, self.b1, self.b2 = b0 / a0, b1 / a0, b2 / a0
        self.a1, self.a2 = -2 * cw / a0, (1 - alpha) / a0
        self.x1 = self.x2 = self.y1 = self.y2 = 0.0

    def tick(self, x):
        y = self.b0 * x + self.b1 * self.x1 + self.b2 * self.x2 - self.a1 * self.y1 - self.a2 * self.y2
        self.x2, self.x1 = self.x1, x
        self.y2, self.y1 = self.y1, y
        return y


def filt(signal, kind, freq, q=0.707):
    f = Biquad(kind, freq, q)
    return [f.tick(x) for x in signal]


# ---------------------------------------------------------------- building blocks

def saw(phase):
    return 2.0 * (phase - math.floor(phase + 0.5))


def square(phase):
    return 1.0 if (phase % 1.0) < 0.5 else -1.0


def noise(rng, seconds):
    return [rng.uniform(-1.0, 1.0) for _ in range(n_samples(seconds))]


def env_exp(length, tau_s, attack_s=0.001):
    a = max(1, n_samples(attack_s))
    out = []
    for i in range(length):
        t = i / SR
        out.append(min(1.0, i / a) * math.exp(-t / tau_s))
    return out


def mul(a, b):
    return [x * y for x, y in zip(a, b)]


def scale(a, g):
    return [x * g for x in a]


def mix_into(dest, src, at_s=0.0, gain=1.0):
    start = n_samples(at_s)
    need = start + len(src)
    if need > len(dest):
        dest.extend([0.0] * (need - len(dest)))
    for i, x in enumerate(src):
        dest[start + i] += x * gain


def oscillator(freq_of_t, shape, length):
    """Integrates the instantaneous frequency so pitch sweeps stay click-free."""
    phase = 0.0
    out = []
    for i in range(length):
        out.append(shape(phase))
        phase += freq_of_t(i / SR) / SR
    return out


def adsr(length, attack, release, sustain_level=1.0):
    a, r = max(1, n_samples(attack)), max(1, n_samples(release))
    out = []
    for i in range(length):
        g = min(1.0, i / a)
        left = length - i
        if left < r:
            g *= left / r
        out.append(g * sustain_level)
    return out


def soft_clip(signal, drive):
    return [math.tanh(x * drive) / math.tanh(drive) for x in signal]


# Vowel formants (Hz): first three, roughly an adult voice.
FORMANTS = {
    "a": (800, 1150, 2900),
    "o": (500, 900, 2800),
    "u": (320, 800, 2500),
    "e": (550, 1800, 2500),
}


def voice(rng, length, pitch_of_t, formants_of_t, breath=0.03, vibrato=(5.5, 0.01)):
    """A glottal-ish saw through three moving band-pass formants."""
    phase = 0.0
    vib_phase = rng.random()
    filters = [Biquad("bp", f, 6.0) for f in FORMANTS["a"]]
    out = []
    for i in range(length):
        t = i / SR
        vib = 1.0 + vibrato[1] * math.sin(TAU * (vibrato[0] * t + vib_phase))
        phase += pitch_of_t(t) * vib / SR
        src = saw(phase) + breath * rng.uniform(-1, 1)
        if i % 64 == 0:  # re-tune formants coarsely; cheap and smooth enough
            for flt, freq in zip(filters, formants_of_t(t)):
                nf = Biquad("bp", freq, 6.0)
                flt.b0, flt.b1, flt.b2, flt.a1, flt.a2 = nf.b0, nf.b1, nf.b2, nf.a1, nf.a2
        out.append(sum(flt.tick(src) * g for flt, g in zip(filters, (1.0, 0.7, 0.35))))
    return out


def lerp(a, b, t):
    return a + (b - a) * min(1.0, max(0.0, t))


# ---------------------------------------------------------------- the sounds

def airhorn(rng):
    length = n_samples(1.3)
    dur = 1.3
    out = [0.0] * length
    # A stacked, detuned minor-third-free "power" horn: root, fifth and octave, saw + square.
    for ratio, gain in ((1.0, 1.0), (1.5, 0.7), (2.0, 0.6), (3.0, 0.3)):
        for detune in (-0.006, 0.0, 0.007):
            base = 466.0 * ratio * (1 + detune)

            def pitch(t, base=base):
                # Quick scoop up from 8% flat, a late sag as the air runs out.
                scoop = 1.0 - 0.08 * math.exp(-t / 0.035)
                sag = 1.0 - 0.09 * max(0.0, (t - 1.0) / 0.3) ** 2
                return base * scoop * sag * (1 + 0.004 * math.sin(TAU * 7.0 * t))

            sig = oscillator(pitch, saw, length)
            sq = oscillator(pitch, square, length)
            for i in range(length):
                out[i] += gain * (0.6 * sig[i] + 0.4 * sq[i])
    shaped = mul(out, adsr(length, 0.012, 0.18))
    shaped = soft_clip(shaped, 2.2)
    shaped = filt(shaped, "lp", 4200, 0.8)
    # Honk body: a mild nasal formant bump.
    nasal = filt(shaped, "bp", 1500, 2.0)
    return [a + 0.5 * b for a, b in zip(shaped, nasal)]


def snare_hit(rng, level=1.0, length_s=0.22):
    length = n_samples(length_s)
    body = oscillator(lambda t: 190.0 * (1 + 0.5 * math.exp(-t / 0.012)), math.sin, length)
    body = mul(body, env_exp(length, 0.045))
    snap = filt(noise(rng, length_s), "bp", 3200, 0.7)
    snap = mul(snap, env_exp(length, 0.07))
    rattle = filt(noise(rng, length_s), "hp", 5000)
    rattle = mul(rattle, env_exp(length, 0.05))
    return [level * (0.9 * b + 1.0 * s + 0.35 * r) for b, s, r in zip(body, snap, rattle)]


def cymbal(rng, length_s, level=1.0):
    length = n_samples(length_s)
    raw = noise(rng, length_s)
    # Metallic shimmer: noise with a few ring-modulated square partials.
    ring = oscillator(lambda t: 6100.0, square, length)
    ring2 = oscillator(lambda t: 8350.0, square, length)
    metal = [n * (0.6 + 0.2 * a + 0.2 * b) for n, a, b in zip(raw, ring, ring2)]
    metal = filt(filt(metal, "hp", 5500), "hp", 5500)
    return scale(mul(metal, env_exp(length, length_s * 0.3, 0.002)), level)


def rimshot(rng):
    out = silence(1.6)
    mix_into(out, snare_hit(rng, 1.0), 0.0)
    mix_into(out, snare_hit(rng, 1.0), 0.17)
    mix_into(out, cymbal(rng, 1.3, 0.8), 0.52)
    return out


def sad_trombone(rng):
    notes = [(233.1, 0.55), (220.0, 0.55), (207.7, 0.55), (196.0, 1.15)]
    total = sum(d for _, d in notes) + 0.15
    out = silence(total)
    at = 0.0
    for index, (freq, dur) in enumerate(notes):
        length = n_samples(dur)
        last = index == len(notes) - 1

        def pitch(t, freq=freq, dur=dur, last=last):
            slide = 1.0
            if last:  # the final note sags a whole tone and wobbles
                slide = 1.0 - 0.11 * max(0.0, (t - 0.25) / (dur - 0.25)) ** 1.4
            wob = 1.0 + (0.012 * min(1.0, t / 0.4) if last else 0.004) * math.sin(TAU * 5.2 * t)
            return freq * slide * wob

        sig = oscillator(pitch, saw, length)
        sig2 = oscillator(lambda t: pitch(t) * 1.004, saw, length)
        raw = [0.5 * (a + b) for a, b in zip(sig, sig2)]
        # "Wah": a low-pass that opens and closes over the note (the mute).
        f = Biquad("lp", 600, 1.4)
        shaped = []
        for i, x in enumerate(raw):
            t = i / dur / SR
            if i % 48 == 0:
                cutoff = 500 + 1700 * math.sin(math.pi * min(1.0, t)) ** 1.5
                nf = Biquad("lp", cutoff, 1.4)
                f.b0, f.b1, f.b2, f.a1, f.a2 = nf.b0, nf.b1, nf.b2, nf.a1, nf.a2
            shaped.append(f.tick(x))
        shaped = mul(shaped, adsr(length, 0.04, 0.12 if not last else 0.25))
        mix_into(out, shaped, at, 1.0)
        at += dur
    return out


def crickets(rng):
    total = 2.6
    length = n_samples(total)
    out = [0.0] * length
    # Two crickets on different pitches; each chirps in bursts of fast pulses.
    for carrier, pulse_hz, burst_gap, burst_len, offset, gain in (
        (4300.0, 38.0, 0.55, 0.26, 0.00, 1.0),
        (5100.0, 44.0, 0.47, 0.20, 0.21, 0.6),
    ):
        phase = 0.0
        for i in range(length):
            t = i / SR
            local = (t - offset) % burst_gap
            if t >= offset and local < burst_len:
                # Pulse train: each pulse is a raised half-sine, so it reads as a "tick-tick-tick".
                p = (local * pulse_hz) % 1.0
                pulse = math.sin(math.pi * p) ** 2 if p < 0.7 else 0.0
                swell = math.sin(math.pi * local / burst_len) ** 0.5
                phase += (carrier * (1 + 0.01 * pulse)) / SR
                out[i] += gain * pulse * swell * math.sin(TAU * phase)
            else:
                phase += carrier / SR
    out = filt(out, "bp", 4700, 0.5)
    quiet_bed = scale(filt(noise(rng, total), "bp", 6500, 1.0), 0.02)
    return [a + b for a, b in zip(out, quiet_bed)]


def record_scratch(rng):
    total = 0.95
    length = n_samples(total)
    # A hand-moved platter: speed swings forward and back, then the motor drops out.
    def speed(t):
        if t < 0.12:
            return lerp(0.2, 2.6, t / 0.12)
        if t < 0.24:
            return lerp(2.6, -2.0, (t - 0.12) / 0.12)
        if t < 0.36:
            return lerp(-2.0, 3.0, (t - 0.24) / 0.12)
        if t < 0.46:
            return lerp(3.0, 1.0, (t - 0.36) / 0.10)
        return max(0.0, 1.0 - ((t - 0.46) / 0.40) ** 1.6 * 1.0)

    phase = 0.0
    out = []
    grit = noise(rng, total)
    for i in range(length):
        t = i / SR
        s = speed(t)
        phase += abs(s) * 330.0 / SR
        tone = 0.7 * saw(phase) + 0.3 * square(phase * 2.0)
        amp = min(1.0, abs(s) * 1.1) * (0.4 + 0.6 * abs(math.sin(TAU * 11 * t)) if t < 0.46 else 1.0)
        out.append((tone + 0.55 * grit[i]) * amp)
    out = filt(out, "bp", 2200, 0.45)
    out = soft_clip(out, 2.0)
    return mul(out, adsr(length, 0.004, 0.06))


def applause(rng):
    total = 2.6
    length = n_samples(total)
    out = [0.0] * length
    claps = 520
    for _ in range(claps):
        # Crowd density swells in, holds, thins out.
        u = rng.random()
        t = (0.05 + 2.3 * (u ** 0.9)) if rng.random() < 0.9 else rng.uniform(0.0, total - 0.1)
        density = math.sin(math.pi * min(1.0, t / total)) ** 0.7
        if rng.random() > density:
            continue
        dur = rng.uniform(0.010, 0.026)
        center = rng.uniform(1200, 3600)
        burst = filt(noise(rng, dur), "bp", center, 1.2)
        burst = mul(burst, env_exp(len(burst), dur * 0.35, 0.0006))
        mix_into(out, burst, t, rng.uniform(0.4, 1.0))
    out = filt(out, "hp", 350)
    return mul(out, adsr(len(out), 0.08, 0.35))


def bonk(rng):
    length = n_samples(0.55)
    # Cartoon bonk: a woody tone dropping in pitch plus a short knock transient.
    tone = oscillator(lambda t: 170.0 + 520.0 * math.exp(-t / 0.045), math.sin, length)
    tone2 = oscillator(lambda t: 2.76 * (170.0 + 520.0 * math.exp(-t / 0.04)), math.sin, length)
    wood = [a + 0.35 * b * math.exp(-i / SR / 0.05) for i, (a, b) in enumerate(zip(tone, tone2))]
    wood = mul(wood, env_exp(length, 0.11, 0.0008))
    knock = mul(filt(noise(rng, 0.55), "bp", 1800, 1.0), env_exp(length, 0.012, 0.0004))
    # A small after-boing.
    boing = oscillator(lambda t: 260.0 + 28.0 * math.sin(TAU * 17.0 * t), math.sin, length)
    boing = mul(boing, [0.0 if i < n_samples(0.08) else g for i, g in enumerate(env_exp(length, 0.16))])
    return [w + 0.8 * k + 0.18 * b for w, k, b in zip(wood, knock, boing)]


def bass_drop(rng):
    total = 2.0
    length = n_samples(total)
    def pitch(t):
        return 34.0 + 190.0 * math.exp(-t / 0.55)
    sub = oscillator(pitch, math.sin, length)
    grit = oscillator(lambda t: pitch(t) * 2.0, math.sin, length)
    out = [a + 0.25 * b for a, b in zip(sub, grit)]
    out = soft_clip(out, 2.5)
    thump = mul(filt(noise(rng, total), "lp", 400), env_exp(length, 0.03, 0.0005))
    out = [a + 0.9 * b for a, b in zip(out, thump)]
    tail = [math.exp(-max(0.0, i / SR - 0.5) / 0.55) for i in range(length)]
    return mul(mul(out, tail), adsr(length, 0.004, 0.2))


def wow(rng):
    total = 0.95
    length = n_samples(total)

    def pitch(t):  # up then down, a surprised "wow"
        return 190.0 + 90.0 * math.sin(math.pi * min(1.0, t / total)) ** 1.2 - 25.0 * (t / total)

    def formants(t):
        u = t / total
        if u < 0.28:    # w -> a
            k = u / 0.28
            return tuple(lerp(FORMANTS["u"][j], FORMANTS["a"][j], k) for j in range(3))
        if u < 0.62:    # a, held
            return FORMANTS["a"]
        k = (u - 0.62) / 0.38  # a -> o -> u closing
        mid = tuple(lerp(FORMANTS["a"][j], FORMANTS["o"][j], min(1.0, k * 1.6)) for j in range(3))
        return tuple(lerp(mid[j], FORMANTS["u"][j], max(0.0, k - 0.4) / 0.6) for j in range(3))

    out = voice(rng, length, pitch, formants, breath=0.02)
    return mul(out, adsr(length, 0.05, 0.15))


def laugh_track(rng):
    total = 2.5
    out = silence(total)
    # A small crowd, each laughing "ha ha ha ha": voiced bursts with an h-breath onset.
    people = [(0.00, 1.00, 215), (0.04, 0.85, 175), (0.07, 0.80, 255), (0.02, 0.7, 140)]
    for offset, gain, base in people:
        hahas = 7
        t = 0.1 + offset
        for k in range(hahas):
            dur = 0.17 - 0.004 * k
            length = n_samples(dur)
            fall = 1.0 - 0.025 * k
            top = base * fall * rng.uniform(0.97, 1.03)
            sig = voice(
                rng, length,
                lambda s, top=top, dur=dur: top * (1.18 - 0.28 * (s / dur)),
                lambda s: FORMANTS["a"],
                breath=0.25, vibrato=(7.0, 0.015),
            )
            burst = mul(sig, [min(1.0, i / n_samples(0.012)) * math.exp(-i / SR / 0.11) for i in range(length)])
            hiss = scale(mul(filt(noise(rng, dur), "hp", 2500), env_exp(length, 0.02, 0.002)), 0.4)
            burst = [a + b for a, b in zip(burst, hiss)]
            mix_into(out, burst, t, gain * (1.0 - 0.04 * k))
            t += 0.215 + rng.uniform(-0.012, 0.012)
            if t > total - 0.2:
                break
    return mul(out, adsr(len(out), 0.02, 0.3))


def ding(rng):
    total = 1.7
    length = n_samples(total)
    out = [0.0] * length
    # A struck bell: inharmonic partials, the high ones dying first.
    for ratio, gain, tau in ((1.0, 1.0, 0.9), (2.0, 0.55, 0.55), (2.76, 0.4, 0.35), (4.07, 0.22, 0.2), (5.4, 0.12, 0.12)):
        freq = 1320.0 * ratio
        for i in range(length):
            t = i / SR
            out[i] += gain * math.sin(TAU * freq * t) * math.exp(-t / tau)
    for i in range(min(length, n_samples(0.003))):
        out[i] *= i / n_samples(0.003)
    return out


def fail_buzzer(rng):
    total = 0.95
    out = silence(total)
    # The game-show "wrong" buzzer: a gritty low square pair, two pulses.
    for start, dur in ((0.0, 0.42), (0.5, 0.45)):
        length = n_samples(dur)
        a = oscillator(lambda t: 118.0, square, length)
        b = oscillator(lambda t: 124.5, saw, length)
        c = oscillator(lambda t: 236.0, square, length)
        sig = [0.5 * x + 0.35 * y + 0.2 * z for x, y, z in zip(a, b, c)]
        sig = filt(soft_clip(sig, 1.8), "lp", 2400, 0.9)
        mix_into(out, mul(sig, adsr(length, 0.006, 0.03)), start)
    return out


def drumroll(rng):
    total = 2.3
    out = silence(total + 0.8)
    t = 0.0
    hit = 0
    while t < total - 0.05:
        u = t / total
        interval = lerp(0.075, 0.034, u ** 0.8)
        level = lerp(0.25, 0.85, u ** 1.2) * (0.78 if hit % 2 else 1.0)
        mix_into(out, snare_hit(rng, level, 0.14), t)
        t += interval * rng.uniform(0.96, 1.04)
        hit += 1
    # The accent that closes the roll.
    mix_into(out, snare_hit(rng, 1.1, 0.22), total - 0.02)
    mix_into(out, cymbal(rng, 0.75, 0.7), total - 0.02)
    return out[: n_samples(total + 0.7)]


def crowd_cheer(rng):
    total = 2.6
    length = n_samples(total)
    out = [0.0] * length
    # Many voices shouting "wooo": rising pitch, open vowel, staggered starts.
    for _ in range(14):
        start = rng.uniform(0.0, 0.55)
        dur = rng.uniform(1.0, 1.9)
        n = n_samples(dur)
        base = rng.uniform(150, 330)
        rise = rng.uniform(1.15, 1.45)

        def pitch(t, base=base, rise=rise, dur=dur):
            return base * lerp(1.0, rise, min(1.0, t / (dur * 0.45)))

        def formants(t, dur=dur):
            k = min(1.0, t / (dur * 0.3))
            return tuple(lerp(FORMANTS["u"][j], FORMANTS["a"][j], k) for j in range(3))

        sig = voice(rng, n, pitch, formants, breath=0.2, vibrato=(rng.uniform(5, 7), 0.012))
        sig = mul(sig, adsr(n, 0.07, 0.5, 1.0))
        mix_into(out, sig, start, rng.uniform(0.5, 1.0))
    # Claps and a roar under it.
    roar = scale(filt(noise(rng, total), "bp", 1600, 0.5), 0.35)
    roar = mul(roar, adsr(length, 0.15, 0.8))
    return [a + b for a, b in zip(out, roar)]


SOUNDS = [
    ("airhorn", airhorn, 101),
    ("rimshot", rimshot, 102),
    ("sadTrombone", sad_trombone, 103),
    ("crickets", crickets, 104),
    ("recordScratch", record_scratch, 105),
    ("applause", applause, 106),
    ("bonk", bonk, 107),
    ("bassDrop", bass_drop, 108),
    ("wow", wow, 109),
    ("laughTrack", laugh_track, 110),
    ("ding", ding, 111),
    ("failBuzzer", fail_buzzer, 112),
    ("drumroll", drumroll, 113),
    ("crowdCheer", crowd_cheer, 114),
]

MAX_SECONDS = 3.0
PEAK = 10 ** (-3.0 / 20.0)


def finish(signal):
    """Trim to the length bound, remove DC, short fades, peak-normalise to -3 dBFS."""
    signal = signal[: n_samples(MAX_SECONDS)]
    mean = sum(signal) / len(signal)
    signal = [x - mean for x in signal]
    fade = n_samples(0.004)
    for i in range(min(fade, len(signal))):
        signal[i] *= i / fade
        signal[-1 - i] *= i / fade
    peak = max(abs(x) for x in signal) or 1.0
    return [x * PEAK / peak for x in signal]


def write_wav(path, signal):
    with wave.open(str(path), "wb") as w:
        w.setnchannels(1)
        w.setsampwidth(2)
        w.setframerate(SR)
        w.writeframes(b"".join(struct.pack("<h", int(round(max(-1.0, min(1.0, x)) * 32767))) for x in signal))


def main(argv):
    out_dir = Path(argv[1]) if len(argv) > 1 else Path("wav")
    out_dir.mkdir(parents=True, exist_ok=True)
    for key, fn, seed in SOUNDS:
        signal = finish(fn(random.Random(seed)))
        write_wav(out_dir / f"{key}.wav", signal)
        print(f"{key}: {len(signal) / SR:.2f} s")


if __name__ == "__main__":
    main(sys.argv)
