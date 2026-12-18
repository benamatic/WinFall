import asyncio
import sys
from contextlib import aclosing
from types import SimpleNamespace

import pytest

from freefall.audio import sources


class SoundDevice:
    class PortAudioError(Exception):
        pass

    def __init__(self):
        self.devices = [
            {"name": "Desk microphone", "hostapi": 0, "max_input_channels": 1, "default_samplerate": 48000},
            {"name": "Headset microphone", "hostapi": 1, "max_input_channels": 1, "default_samplerate": 48000},
            {"name": "Speakers", "hostapi": 1, "max_input_channels": 0, "default_samplerate": 48000},
        ]
        self.default = SimpleNamespace(device=[0, 2])
        self.opened = []

    def query_devices(self, index=None, kind=None):
        if kind == "input":
            return self.devices[self.default.device[0] if index is None else index]
        return self.devices

    def query_hostapis(self):
        return [{"name": "MME"}, {"name": "Windows WASAPI"}]

    def check_input_settings(self, device, samplerate, **_settings):
        if device == 1 and samplerate != 48000:
            raise self.PortAudioError("native rate required")

    def RawInputStream(self, **settings):
        self.opened.append(settings)

        class Stream:
            def __enter__(self):
                frames = settings["blocksize"]
                settings["callback"](bytes(frames * 2), frames, None, None)

            def __exit__(self, *_):
                pass

        return Stream()


def test_microphone_identity_survives_host_catalog_order_and_rejects_ambiguity():
    fake = SoundDevice()
    devices = sources.input_devices(fake)
    assert devices[0]["id"] == "default" and "Desk microphone" in devices[0]["name"]
    selected = next(device["id"] for device in devices if "Headset" in device["name"])
    assert sources.resolve_input_device(selected, fake) == 1
    fake.devices = [fake.devices[1], fake.devices[0], fake.devices[2]]
    assert sources.resolve_input_device(selected, fake) == 0
    fake.devices.insert(0, fake.devices[0].copy())
    with pytest.raises(RuntimeError, match="unavailable or ambiguous"):
        sources.resolve_input_device(selected, fake)
    assert all(device["id"] != selected for device in sources.input_devices(fake))
    assert sources.resolve_input_device("default", fake) is None


def test_selected_stream_opens_requested_device_and_resamples_native_rate(monkeypatch):
    fake = SoundDevice()
    monkeypatch.setitem(sys.modules, "sounddevice", fake)
    selected = next(device["id"] for device in sources.input_devices(fake) if "Headset" in device["name"])

    async def capture():
        async with aclosing(sources.mic_chunks(device_id=selected)) as stream:
            return await anext(stream)

    pcm, rate = asyncio.run(capture())
    assert fake.opened[0]["device"] == 1
    assert fake.opened[0]["samplerate"] == 48000
    assert rate == 16000 and len(pcm) == 960


def test_missing_selected_device_does_not_open_default(monkeypatch):
    fake = SoundDevice()
    monkeypatch.setitem(sys.modules, "sounddevice", fake)
    selected = next(device["id"] for device in sources.input_devices(fake) if "Headset" in device["name"])
    fake.devices.pop(1)

    async def capture():
        async with aclosing(sources.mic_chunks(device_id=selected)) as stream:
            await anext(stream)

    with pytest.raises(RuntimeError, match="unavailable or ambiguous"):
        asyncio.run(capture())
    assert not fake.opened

@pytest.mark.parametrize("kind", ["backlog", "status", "short-frame"])
def test_discontinuous_microphone_refuses_buffered_audio(monkeypatch, kind):
    fake = SoundDevice()
    monkeypatch.setitem(sys.modules, "sounddevice", fake)
    selected = next(device["id"] for device in sources.input_devices(fake) if "Headset" in device["name"])

    async def capture():
        async with aclosing(sources.mic_chunks(device_id=selected)) as stream:
            await anext(stream)
            settings = fake.opened[0]
            frames = settings["blocksize"]
            callback = settings["callback"]
            callback(bytes(frames * 2), frames, None, None)
            if kind == "backlog":
                for _ in range(sources.MIC_BACKLOG_MS // sources.CHUNK_MS + 1):
                    callback(bytes(frames * 2), frames, None, None)
            elif kind == "status":
                callback(bytes(frames * 2), frames, None, True)
            else:
                callback(bytes(frames * 2 - 2), frames, None, None)
            # An overflowing producer must not replay its queued prefix.
            await anext(stream)

    with pytest.raises(RuntimeError, match="Restart listening on the selected microphone"):
        asyncio.run(capture())
