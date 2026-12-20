"""Compares how a song sounds through the bot and through another player, by measuring what this PC plays (Windows).

    python soundcheck.py device                          which output would be recorded (records nothing)
    python soundcheck.py record <name> [seconds]         records it to <name>.wav in the current folder (default 45 s)
    python soundcheck.py compare <reference> <other>     tone by range, level, stereo width and peaks
        --eq <eq.txt>                                    adds what the bot's tuning alone should do
    python soundcheck.py selftest                        checks the comparison on made-up sound

Recording takes everything the PC plays, people in a call included, but never the microphone: tell them first, and
delete the .wav files afterwards. It's taken before a headset's own EQ. Needs: pip install pyaudiowpatch numpy scipy
"""
import math
import re
import sys
import time
import wave

import numpy as np

RATE = 48000
BANDS = [25, 40, 63, 100, 160, 250, 400, 630, 1000, 1600, 2500, 4000, 6300, 10000, 16000]


def db(x):
    return 10 * math.log10(x + 1e-30)


def save(name, x, rate=RATE):
    with wave.open(name + '.wav', 'wb') as w:
        w.setnchannels(x.shape[1])
        w.setsampwidth(4)
        w.setframerate(rate)
        w.writeframes((x * 2**31).clip(-2**31, 2**31 - 1).astype('<i4').tobytes())


def load(name):
    from scipy import signal
    with wave.open(name.removesuffix('.wav') + '.wav') as w:
        rate, channels = w.getframerate(), w.getnchannels()
        x = np.frombuffer(w.readframes(w.getnframes()), '<i4').astype(float) / 2**31
    x = x.reshape(-1, channels)[:, :2]
    if x.shape[1] == 1:
        x = np.repeat(x, 2, 1)
    return signal.resample_poly(x, RATE, rate) if rate != RATE else x


def record(name, seconds):
    import pyaudiowpatch as pyaudio
    audio = pyaudio.PyAudio()
    try:
        device = audio.get_default_wasapi_loopback()
        rate, channels = int(device['defaultSampleRate']), device['maxInputChannels']
        print(f"output: {device['name']}, {rate} Hz, {channels} channels")
        if name is None:
            return
        parts = []

        def got(data, *_):
            parts.append(data)
            return None, pyaudio.paContinue

        stream = audio.open(format=pyaudio.paInt32, channels=channels, rate=rate, input=True,
                            input_device_index=device['index'], frames_per_buffer=1024, stream_callback=got)
        time.sleep(seconds)
        stream.stop_stream()
        stream.close()
    finally:
        audio.terminate()
    if not parts:
        sys.exit('Nothing came in: is anything playing on that output?')
    x = np.frombuffer(b''.join(parts), '<i4').astype(float).reshape(-1, channels) / 2**31
    save(name, x, rate)
    print(f'{name}.wav: {len(x) / rate:.1f} s, peak {db(abs(x).max() ** 2):.1f} dB, average {db((x ** 2).mean()):.1f} dB')


def tuning(path):
    """What the filters in eq.txt do at each band, in dB (the formulas are the ones in src/music/eq.rs)."""
    line = r'^Filter[^:]*: ON (PK|LSC|HSC) Fc ([\d.]+) Hz Gain (-?[\d.]+) dB Q ([\d.]+)'
    total = np.zeros(len(BANDS))
    for kind, hz, gain, q in re.findall(line, open(path, encoding='utf8').read(), re.M):
        w, amp = 2 * math.pi * float(hz) / RATE, 10 ** (float(gain) / 40)
        c, alpha = math.cos(w), math.sin(w) / 2 / float(q)
        if kind == 'PK':
            b, a = [1 + alpha * amp, -2 * c, 1 - alpha * amp], [1 + alpha / amp, -2 * c, 1 - alpha / amp]
        else:
            s, k = (1 if kind == 'LSC' else -1), 2 * math.sqrt(amp) * alpha
            p, m = amp + 1, amp - 1
            b = [amp * (p - s * m * c + k), s * 2 * amp * (m - s * p * c), amp * (p - s * m * c - k)]
            a = [p + s * m * c + k, -s * 2 * (m + s * p * c), p + s * m * c - k]
        for i, f in enumerate(BANDS):
            z = np.exp(-2j * math.pi * f / RATE)
            total[i] += db(abs((b[0] + b[1] * z + b[2] * z * z) / (a[0] + a[1] * z + a[2] * z * z)) ** 2)
    return total


def compare(reference, other, eq=None):
    from scipy import signal
    a, b = load(reference), load(other)

    def envelope(x):  # 1 ms steps
        return signal.detrend(signal.decimate(abs(x.mean(1)), 48, ftype='fir'))

    ea, eb = envelope(a), envelope(b)
    c = signal.correlate(ea, eb, method='fft')
    lag = int(c.argmax()) - (len(eb) - 1)
    match = c.max() / math.sqrt((ea ** 2).sum() * (eb ** 2).sum())
    a, b = (a[lag * 48:], b) if lag > 0 else (a, b[-lag * 48:])
    n = min(len(a), len(b))
    a, b = a[:n], b[:n]
    print(f'lined up by {lag / 1000:+.2f} s, {n / RATE:.0f} s compared, match {match:.2f}'
          + ('  <- probably not the same part of the same song' if match < 0.5 else ''))

    def spectrum(x):
        f, p = signal.welch(x, RATE, nperseg=8192, axis=0)
        return np.array([p.sum(1)[(f >= hz / 2 ** (1 / 3)) & (f < hz * 2 ** (1 / 3))].sum() for hz in BANDS])

    def middle(x):  # tone only: the overall level is taken off
        return x - np.median(x[3:13])

    tone = middle(10 * np.log10((spectrum(b) + 1e-30) / (spectrum(a) + 1e-30)))
    expected = middle(tuning(eq)) if eq else None
    print(f"\n{'':>9}measured" + ('   tuning alone   left over' if eq else ''))
    for i, hz in enumerate(BANDS):
        print(f'{hz:>6} Hz {tone[i]:+7.1f}' + (f'{expected[i]:+15.1f}{tone[i] - expected[i]:+12.1f}' if eq else ''))
    for name, x in (reference, a), (other, b):
        mid, side = x.mean(1), (x[:, 0] - x[:, 1]) / 2
        power = (x ** 2).mean()
        print(f'{name}: level {db(power):.1f} dB, width (side against middle) '
              f'{db((side ** 2).mean() / ((mid ** 2).mean() + 1e-30)):.1f} dB, '
              f'peaks over average {db(abs(x).max() ** 2 / power):.1f} dB')
    return tone


def selftest():
    import os
    import tempfile
    from scipy import signal
    rng = np.random.default_rng(1)
    n = RATE * 12
    x = signal.sosfilt(signal.butter(2, 30, 'hp', fs=RATE, output='sos'), np.cumsum(rng.normal(size=(n, 2)), 0), axis=0)
    x *= (1 + np.repeat(rng.random(n // 4800), 4800))[:, None]
    x /= abs(x).max() * 2
    bump = signal.sosfilt(signal.butter(2, [200, 320], 'bp', fs=RATE, output='sos'), x, axis=0)
    y = np.vstack([np.zeros((RATE // 2, 2)), x + bump])[:n] * 0.1
    with tempfile.TemporaryDirectory() as folder:
        one, two = os.path.join(folder, 'a'), os.path.join(folder, 'b')
        save(one, x)
        save(two, y)
        tone = compare(one, two)
    assert BANDS[int(tone.argmax())] == 250 and 4 < tone.max() < 6, 'the bump at 250 Hz was not found'
    print('\nselftest passed: a bump at 250 Hz was found, despite half a second of delay and a lower level')


if __name__ == '__main__':
    args = sys.argv[1:]
    path = None
    if '--eq' in args:
        at = args.index('--eq')
        path = args[at + 1]
        del args[at:at + 2]
    if args[:1] == ['device']:
        record(None, 0)
    elif args[:1] == ['record'] and len(args) in (2, 3):
        record(args[1], float(args[2]) if len(args) == 3 else 45)
    elif args[:1] == ['compare'] and len(args) == 3:
        compare(args[1], args[2], path)
    elif args == ['selftest']:
        selftest()
    else:
        sys.exit(__doc__)
