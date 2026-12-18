"""Audio sources yielding mono PCM16 chunks: WAV files (real-time paced or
fast) and the live microphone (optional `voice` extra)."""

from __future__ import annotations

import array
import asyncio
import base64
import json
import os
import threading
import wave
from collections import deque
from pathlib import Path
from typing import AsyncIterator

CHUNK_MS = 30
MIC_BACKLOG_MS = 1500


def read_wav(path: str | Path) -> tuple[bytes, int]:
    """Return (mono PCM16LE bytes, sample_rate). Reject incomplete frames before transcription."""
    with wave.open(str(path), "rb") as w:
        if w.getsampwidth() != 2:
            raise ValueError("only 16-bit PCM WAV is supported")
        rate = w.getframerate()
        ch = w.getnchannels()
        frames = w.getnframes()
        data = w.readframes(frames)
        if len(data) != frames * ch * 2:
            raise ValueError("truncated PCM WAV: audio ends before the declared frame count")
        # getnframes() rounds down. A further read stays inside the WAV data chunk.
        if w.readframes(1):
            raise ValueError("truncated PCM WAV: incomplete final frame")
    if ch == 1:
        return data, rate
    samples = array.array("h")
    samples.frombytes(data)
    mono = array.array("h", (sum(samples[i : i + ch]) // ch for i in range(0, len(samples), ch)))
    return mono.tobytes(), rate


def write_wav(path: str | Path, pcm: bytes, rate: int) -> None:
    if rate <= 0:
        raise ValueError("WAV sample rate must be positive")
    if len(pcm) % 2:
        raise ValueError("PCM16 audio must contain whole samples")
    with wave.open(str(path), "wb") as w:
        w.setnchannels(1)
        w.setsampwidth(2)
        w.setframerate(rate)
        w.writeframes(pcm)


def resample(pcm: bytes, src: int, dst: int) -> bytes:
    """Linear resampling of mono PCM16, good enough for speech."""
    if src == dst:
        return pcm
    s = array.array("h")
    s.frombytes(pcm)
    n = int(len(s) * dst / src)
    if src > dst > 0 and src % dst == 0:
        # Every output lands on an input sample. Keep the same floor length.
        step = src // dst
        return s[: n * step : step].tobytes()
    out = array.array("h", [0]) * n
    if 3 * src == 2 * dst:
        # Every input pair produces three points; the last interpolation
        # holds the final sample when its following sample isn't available.
        even, odd = s[::2], s[1::2]
        out[::3] = even
        out[1::3] = array.array("h", (int((a + 2 * b) / 3) for a, b in zip(even, odd)))
        out[2::3] = array.array("h", (int((2 * a + b) / 3) for a, b in zip(odd, even[1:] + s[-1:])))
        return out.tobytes()
    if 2 * src == 3 * dst:
        # 24 kHz to 16 kHz: each triple yields its first sample and the midpoint
        # of the other two. A trailing pair contributes only its first sample.
        out[::2] = s[:-1:3]
        for i, a, b in zip(range(1, n, 2), s[1::3], s[2::3]):
            out[i] = int((a + b) / 2)  # truncate toward zero, including negative halves
        return out.tobytes()
    for i in range(n):
        pos = i * src / dst
        j = int(pos)
        frac = pos - j
        a = s[j] if j < len(s) else 0
        b = s[j + 1] if j + 1 < len(s) else a
        out[i] = int(a + (b - a) * frac)
    return out.tobytes()


async def wav_chunks(
    path: str | Path, realtime: bool = True, chunk_ms: int = CHUNK_MS
) -> AsyncIterator[tuple[bytes, int]]:
    # PowerShell can pass ~ through to --voice-file. Keep explicit ./~/ paths literal.
    source = Path(path).expanduser() if str(path).startswith(("~/", "~" + os.sep)) else path
    try:
        pcm, rate = read_wav(source)
    except OSError as exc:
        # Keep the user's spelling in errors so a profile name cannot break redirected output.
        if exc.filename == str(source):
            exc.filename = str(path)
        raise
    step = rate * chunk_ms // 1000 * 2
    for i in range(0, len(pcm), step):
        if realtime:
            await asyncio.sleep(chunk_ms / 1000)
        yield pcm[i : i + step], rate


def _input_identity(host: str, name: str) -> str:
    value = json.dumps([host, name], ensure_ascii=False, separators=(",", ":")).encode("utf-8")
    return "pa:" + base64.urlsafe_b64encode(value).decode("ascii").rstrip("=")


def input_devices(sd=None) -> list[dict]:
    """Enumerate the exact PortAudio inputs used by the worker, without recording."""
    if sd is None:
        import sounddevice as sd
    devices = sd.query_devices()
    hosts = sd.query_hostapis()
    default = sd.default.device[0]
    candidates = []
    for index, device in enumerate(devices):
        if device["max_input_channels"] < 1:
            continue
        host = str(hosts[device["hostapi"]]["name"])
        name = str(device["name"])
        candidates.append((index, _input_identity(host, name), f"{name} ({host})"))
    counts = {}
    for _, identity, _ in candidates:
        counts[identity] = counts.get(identity, 0) + 1
    default_name = next((name for index, _, name in candidates if index == default), None)
    return [{"id": "default", "name": "System default" + (f" — {default_name}" if default_name else "")}] + [
        {"id": identity, "name": name} for _, identity, name in candidates if counts[identity] == 1
    ]


def resolve_input_device(identity: str | None, sd=None) -> int | None:
    """Resolve a saved host+name strictly; never substitute a different input."""
    if identity in (None, "default"):
        return None
    if sd is None:
        import sounddevice as sd
    devices = sd.query_devices()
    hosts = sd.query_hostapis()
    matches = [
        index for index, device in enumerate(devices)
        if device["max_input_channels"] > 0
        and _input_identity(str(hosts[device["hostapi"]]["name"]), str(device["name"])) == identity
    ]
    if len(matches) != 1:
        raise RuntimeError("The selected microphone is unavailable or ambiguous. Choose another input explicitly.")
    return matches[0]


async def mic_chunks(rate: int = 16000, chunk_ms: int = CHUNK_MS,
                     device_id: str | None = None) -> AsyncIterator[tuple[bytes, int]]:
    """Live microphone via sounddevice (pip install 'freefall[voice]')."""
    try:
        import sounddevice as sd
    except ImportError as exc:  # pragma: no cover - optional
        raise RuntimeError("live mic needs the voice extra: pip install 'freefall[voice]'") from exc
    if rate <= 0 or chunk_ms <= 0:
        raise ValueError("Microphone rate and chunk duration must be positive.")
    loop = asyncio.get_running_loop()
    # Bound data on the producer thread, including while the asyncio loop is
    # busy. A single coalesced wakeup avoids a backlog of scheduled callbacks.
    ready = asyncio.Event()
    lock = threading.Lock()
    pending = deque()
    max_chunks = max(1, MIC_BACKLOG_MS // chunk_ms)
    fault = None
    notified = False
    closed = False

    def cb(indata, frames, t, status):  # pragma: no cover - needs hardware
        nonlocal fault, notified
        with lock:
            if closed or fault is not None:
                return
            if status or len(indata) != frames * 2:
                fault = "Microphone audio was interrupted or incomplete."
            elif len(pending) >= max_chunks:
                fault = "Microphone processing fell behind real-time audio."
            else:
                pending.append(bytes(indata))
            if fault is not None:
                pending.clear()
            if not notified:
                notified = True
                loop.call_soon_threadsafe(ready.set)

    device = resolve_input_device(device_id, sd)
    stream_rate = rate
    try:
        sd.check_input_settings(device=device, samplerate=stream_rate, channels=1, dtype="int16")
    except (ValueError, sd.PortAudioError):
        stream_rate = int(sd.query_devices(device, "input")["default_samplerate"])
        sd.check_input_settings(device=device, samplerate=stream_rate, channels=1, dtype="int16")
    blocksize = stream_rate * chunk_ms // 1000
    label = "default microphone" if device_id in (None, "default") else "selected microphone"
    try:
        with sd.RawInputStream(device=device, samplerate=stream_rate, channels=1, dtype="int16",
                               blocksize=blocksize, callback=cb):
            while True:
                await ready.wait()
                with lock:
                    if fault is not None:
                        raise RuntimeError(f"{fault} Restart listening on the {label}.")
                    pcm = pending.popleft()
                    if not pending:
                        ready.clear()
                        notified = False
                yield resample(pcm, stream_rate, rate), rate
    finally:
        with lock:
            closed = True
            pending.clear()
