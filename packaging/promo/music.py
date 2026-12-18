"""An original, upbeat background track for the tour video, made from scratch.

    python3 packaging/promo/music.py <seconds> <out.wav>

112 beats a minute in C major over I-V-vi-IV (C, G, Am, F): soft pads, a
plucked arpeggio, a bass line and light drums, with a short intro without
drums and a last chord that rings out. Everything is synthesised here, so the
track has no licence to clear. Needs numpy.
"""
import sys
import wave

import numpy as np

RATE = 44100
BPM = 112
BEAT = 60 / BPM
BAR = 4 * BEAT
rng = np.random.default_rng(7)


def hz(midi):
    return 440.0 * 2 ** ((midi - 69) / 12)


def env(n, attack, release, total):
    """Attack, hold and release over n samples, in seconds."""
    t = np.arange(n) / RATE
    a = np.clip(t / max(attack, 1e-4), 0, 1)
    r = np.clip((total - t) / max(release, 1e-4), 0, 1)
    return a * r


def lowpass(x, cutoff):
    # One-pole low-pass, run twice for a gentler 12 dB slope.
    a = np.exp(-2 * np.pi * cutoff / RATE)
    for _ in range(2):
        y = np.empty_like(x)
        acc = 0.0
        for i in range(len(x)):
            acc = (1 - a) * x[i] + a * acc
            y[i] = acc
        x = y
    return x


def fast_lowpass(x, cutoff):
    """The same filter through the frequency domain, for long signals."""
    spectrum = np.fft.rfft(x)
    f = np.fft.rfftfreq(len(x), 1 / RATE)
    spectrum /= 1 + (f / cutoff) ** 4
    return np.fft.irfft(spectrum, len(x))


def highpass(x, cutoff):
    spectrum = np.fft.rfft(x)
    f = np.fft.rfftfreq(len(x), 1 / RATE)
    spectrum *= (f / cutoff) ** 4 / (1 + (f / cutoff) ** 4)
    return np.fft.irfft(spectrum, len(x))


def saw(freq, n, detune=0.0):
    t = np.arange(n) / RATE
    phase = (freq * (1 + detune) * t + rng.random()) % 1.0
    return 2 * phase - 1


def pad(notes, seconds):
    n = int(seconds * RATE)
    out = np.zeros(n)
    for note in notes:
        for d in (-0.006, 0.0, 0.006):
            out += saw(hz(note), n, d)
    out = fast_lowpass(out / (3 * len(notes)), 1400)
    return out * env(n, 0.35, 0.6, seconds)


def pluck(note, seconds=0.5):
    n = int(seconds * RATE)
    t = np.arange(n) / RATE
    f = hz(note)
    tone = (np.sin(2 * np.pi * f * t) + 0.35 * np.sin(4 * np.pi * f * t)
            + 0.12 * np.sin(6 * np.pi * f * t))
    return tone * np.exp(-t * 7.5) * np.clip(t / 0.003, 0, 1)


def bass(note, seconds):
    n = int(seconds * RATE)
    t = np.arange(n) / RATE
    f = hz(note)
    tone = np.tanh(1.6 * (np.sin(2 * np.pi * f * t) + 0.3 * np.sin(4 * np.pi * f * t)))
    return tone * np.exp(-t * 3.0) * np.clip(t / 0.005, 0, 1) * env(n, 0.005, 0.03, seconds)


def kick():
    n = int(0.4 * RATE)
    t = np.arange(n) / RATE
    sweep = 48 + 110 * np.exp(-t * 32)
    phase = 2 * np.pi * np.cumsum(sweep) / RATE
    return np.sin(phase) * np.exp(-t * 9)


def clap():
    n = int(0.25 * RATE)
    t = np.arange(n) / RATE
    noise = highpass(rng.standard_normal(n), 900)
    noise = fast_lowpass(noise, 5000)
    bursts = sum(np.exp(-np.clip(t - d, 0, None) * 60) * (t >= d) for d in (0, 0.011, 0.022))
    return noise * (0.6 * bursts + np.exp(-t * 18)) * 0.5


def hat(open_=False):
    n = int((0.18 if open_ else 0.06) * RATE)
    t = np.arange(n) / RATE
    noise = highpass(rng.standard_normal(n), 7000)
    return noise * np.exp(-t * (14 if open_ else 60)) * 0.35


def place(track, sound, at, gain=1.0):
    i = int(at * RATE)
    if i >= len(track):
        return
    end = min(len(track), i + len(sound))
    track[i:end] += gain * sound[: end - i]


def reverb(x, seconds=1.6, mix=0.18):
    n = int(seconds * RATE)
    t = np.arange(n) / RATE
    ir = rng.standard_normal(n) * np.exp(-t * 4.2)
    ir = fast_lowpass(ir, 6000)
    ir[0] = 0
    ir /= np.sqrt(np.sum(ir ** 2))
    size = 1 << int(np.ceil(np.log2(len(x) + n)))
    wet = np.fft.irfft(np.fft.rfft(x, size) * np.fft.rfft(ir, size), size)[: len(x)]
    return (1 - mix) * x + mix * wet


def make(duration):
    n = int((duration + 0.5) * RATE)
    pads, plucks, low, drums = (np.zeros(n) for _ in range(4))
    # C, G, Am, F as MIDI notes: pad voicing, arpeggio, bass root.
    chords = [
        ([60, 64, 67, 72], [72, 76, 79, 84], 36),
        ([59, 62, 67, 71], [71, 74, 79, 83], 43),
        ([57, 60, 64, 69], [69, 72, 76, 81], 45),
        ([57, 60, 65, 69], [69, 72, 77, 81], 41),
    ]
    bars = int(np.ceil(duration / BAR))
    for b in range(bars):
        start = b * BAR
        voicing, arp, root = chords[b % 4]
        last = b == bars - 1
        place(pads, pad(voicing, BAR + (2.5 if last else 0.15)), start)
        pattern = [0, 1, 2, 3, 2, 1, 2, 3]
        for i, k in enumerate(pattern):
            at = start + i * BEAT / 2
            if at < duration:
                place(plucks, pluck(arp[k]), at, 0.9 if i % 2 == 0 else 0.7)
        if b >= 1 and not last:
            for i, step in enumerate([0, 0, 7, 0, 0, 0, 7, 12]):
                place(low, bass(root + step, BEAT / 2), start + i * BEAT / 2)
        elif last:
            place(low, bass(root, BAR * 1.2), start)
        if b >= 2 and not last:
            for beat in range(4):
                at = start + beat * BEAT
                place(drums, kick(), at, 0.95)
                if beat in (1, 3):
                    place(drums, clap(), at, 0.8)
                place(drums, hat(), at + BEAT / 2, 0.42)
                place(drums, hat(), at, 0.18)
            if b % 4 == 3:
                place(drums, hat(True), start + 3.5 * BEAT, 0.5)
        elif last:
            place(drums, kick(), start, 0.9)
    mono = 0.30 * pads + 0.22 * plucks + 0.30 * low + 0.38 * drums
    left = reverb(mono + 0.06 * pads + 0.04 * plucks)
    right = reverb(mono - 0.06 * pads + 0.04 * np.roll(plucks, int(0.012 * RATE)))
    stereo = np.stack([left, right], axis=1)[: int(duration * RATE)]
    # Fade in quickly and out over the last two seconds.
    fade = np.ones(len(stereo))
    fin, fout = int(0.25 * RATE), int(2.0 * RATE)
    fade[:fin] = np.linspace(0, 1, fin)
    fade[-fout:] = np.linspace(1, 0, fout) ** 1.5
    stereo *= fade[:, None]
    stereo -= stereo.mean(axis=0)
    # Loud enough for background music under a silent video, never clipping.
    rms = np.sqrt(np.mean(stereo ** 2))
    stereo *= 10 ** (-19.5 / 20) / max(rms, 1e-9)
    stereo = np.tanh(stereo * 1.1) / np.tanh(1.1)
    peak = np.max(np.abs(stereo))
    if peak > 0.89:
        stereo *= 0.89 / peak
    return stereo


def main():
    seconds, out = float(sys.argv[1]), sys.argv[2]
    audio = make(seconds)
    pcm = (audio * 32767).astype(np.int16)
    with wave.open(out, "wb") as f:
        f.setnchannels(2)
        f.setsampwidth(2)
        f.setframerate(RATE)
        f.writeframes(pcm.tobytes())
    rms = 20 * np.log10(np.sqrt(np.mean(audio ** 2)))
    print(f"{out}: {seconds:.1f} s, peak {20 * np.log10(np.max(np.abs(audio))):.1f} dBFS, rms {rms:.1f} dBFS")


if __name__ == "__main__":
    main()
