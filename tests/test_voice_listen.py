import asyncio
import base64
import json
import sys

from freefall import cli
from freefall.audio import local_speech, sources


def configure_listener(monkeypatch, microphone):
    class Console:
        def isatty(self):
            return True

    class Transcription:
        def __init__(self, *_args):
            pass

        async def warm(self):
            pass

        async def transcribe(self, pcm, rate):
            return f"{len(pcm) // 2 / rate:.2f}s"

    monkeypatch.setattr(sys, "stdin", Console())
    monkeypatch.setattr(local_speech, "problem", lambda _: None)
    monkeypatch.setattr(local_speech, "LocalTranscription", Transcription)
    monkeypatch.setattr(sources, "mic_chunks", microphone)
    return cli.build_parser().parse_args(["voice-listen"])


def events(capsys):
    return [json.loads(line) for line in capsys.readouterr().out.splitlines()]


def test_listener_reports_no_frames_instead_of_false_listening(monkeypatch, capsys):
    async def silent_device():
        await asyncio.Event().wait()
        yield bytes(960), 16000

    args = configure_listener(monkeypatch, silent_device)
    monkeypatch.setattr(cli, "VOICE_MIC_FRAME_TIMEOUT_S", 0.01)
    assert asyncio.run(cli._voice_listen_async(args)) == 2
    recorded = events(capsys)
    assert [item["event"] for item in recorded] == ["ready", "error", "stopped"]
    assert "No audio frames" in recorded[1]["error"]


def test_listener_keeps_short_pause_in_utterance_and_reports_quiet_input(monkeypatch, capsys):
    silent = bytes(960)
    voiced = b"\x00\x20" * 480

    async def microphone():
        for chunk in [silent] * 20 + [voiced] * 12 + [silent] * 24 + [voiced] * 12 + [silent] * 40:
            yield chunk, 16000

    args = configure_listener(monkeypatch, microphone)
    monkeypatch.setattr(cli, "VOICE_NO_SPEECH_REPORT_S", 0.5)
    assert asyncio.run(cli._voice_listen_async(args)) == 0
    recorded = events(capsys)
    assert [item["event"] for item in recorded[:3]] == ["ready", "listening", "input-level"]
    assert "peak -120 dBFS" in recorded[2]["status"]
    assert len([item for item in recorded if item["event"] == "transcript"]) == 1


def test_streamed_utterance_contains_preroll_and_no_duplicate_transcript(monkeypatch, capsys):
    silent = bytes(960)
    voiced = b"\x00\x20" * 480

    async def microphone():
        for chunk in [silent] * 12 + [voiced] * 12 + [silent] * 40:
            yield chunk, 16000

    args = configure_listener(monkeypatch, microphone)
    args.stream_pcm = True
    assert asyncio.run(cli._voice_listen_async(args, initial_streaming=True)) == 0
    recorded = events(capsys)
    kinds = [item["event"] for item in recorded]
    assert kinds.count("audio-start") == kinds.count("audio-end") == 1
    assert "transcript" not in kinds
    chunks = [base64.b64decode(item["pcm"]) for item in recorded if item["event"] == "audio-chunk"]
    assert chunks and max(map(len, chunks)) <= 24000
    assert b"".join(chunks).startswith(bytes(1440))  # one 30 ms silent frame at 24 kHz
    assert any(any(chunk) for chunk in chunks)


def test_stream_option_defaults_to_local_transcription_without_shell_permission(monkeypatch, capsys):
    async def microphone():
        for chunk in [b"\x00\x20" * 480] * 12 + [bytes(960)] * 40:
            yield chunk, 16000

    args = configure_listener(monkeypatch, microphone)
    args.stream_pcm = True
    assert asyncio.run(cli._voice_listen_async(args)) == 0
    kinds = [item["event"] for item in events(capsys)]
    assert "transcript" in kinds
    assert "audio-start" not in kinds and "audio-chunk" not in kinds


async def wait_until(predicate):
    async with asyncio.timeout(1):
        while not predicate():
            await asyncio.sleep(0.001)


def test_hold_to_talk_closes_microphone_between_holds_and_commits_only_on_release(monkeypatch):
    async def run():
        hold = cli.HoldVoiceState()
        stopped = asyncio.Event()
        recorded, chunks, lifetimes = [], [], []
        microphone = asyncio.Queue()

        async def source():
            lifetimes.append("open")
            try:
                while True:
                    yield await microphone.get(), 16000
            finally:
                lifetimes.append("closed")

        class Transcription:
            async def transcribe(self, pcm, rate):
                raise AssertionError("streaming must not transcribe twice")

        args = cli.build_parser().parse_args(["voice-listen", "--hold-to-talk", "--stream-pcm"])
        monkeypatch.setattr(cli, "_voice_listen_event", lambda event, **fields: recorded.append(event))
        worker = asyncio.create_task(cli._hold_to_talk_loop(
            args, stopped, hold, lambda: (True, 0), lambda pcm, rate: chunks.append(pcm), Transcription(), source))
        await wait_until(lambda: recorded == ["hold-ready"])
        assert lifetimes == []
        hold.set(True)
        await wait_until(lambda: lifetimes == ["open"])
        hold.set(True)  # keyboard auto-repeat cannot restart the input
        pcm = b"\x00\x20" * 480
        microphone.put_nowait(pcm)
        await wait_until(lambda: chunks == [pcm])
        assert "audio-end" not in recorded
        hold.set(False)
        await wait_until(lambda: recorded.count("hold-ready") == 2)
        assert lifetimes == ["open", "closed"]
        assert recorded.count("audio-start") == recorded.count("audio-end") == 1
        assert recorded[-2:] == ["audio-end", "hold-ready"]
        hold.set(True)
        await wait_until(lambda: lifetimes[-1] == "open")
        microphone.put_nowait(pcm)
        await wait_until(lambda: len(chunks) == 2)
        hold.set(False, cancel=True)
        await wait_until(lambda: recorded.count("hold-ready") == 3)
        assert recorded.count("audio-start") == 2 and recorded.count("audio-end") == 1
        assert lifetimes == ["open", "closed", "open", "closed"]
        stopped.set()
        await asyncio.wait_for(worker, 1)

    asyncio.run(run())


def test_hold_local_transcription_cancel_and_cap(monkeypatch):
    async def run():
        hold = cli.HoldVoiceState()
        stopped = asyncio.Event()
        recorded, lifetimes, calls = [], [], []
        transcription_started = asyncio.Event()
        transcription_cancelled = asyncio.Event()

        async def source():
            lifetimes.append("open")
            try:
                yield b"\x00\x20" * 960, 16000
                await asyncio.Event().wait()
            finally:
                lifetimes.append("closed")

        class Transcription:
            async def transcribe(self, pcm, rate):
                calls.append((len(pcm), rate))
                if len(calls) == 1:
                    return "held words"
                transcription_started.set()
                try:
                    await asyncio.Event().wait()
                finally:
                    transcription_cancelled.set()

        args = cli.build_parser().parse_args(["voice-listen", "--hold-to-talk", "--max-utterance-s", "0.03"])
        monkeypatch.setattr(cli, "_voice_listen_event", lambda event, **fields: recorded.append((event, fields)))
        worker = asyncio.create_task(cli._hold_to_talk_loop(
            args, stopped, hold, lambda: (False, 0), lambda *_: None, Transcription(), source))
        await wait_until(lambda: len(recorded) == 1)
        hold.set(True)
        await wait_until(lambda: lifetimes == ["open", "closed"])
        assert not calls  # cap closes the device but does not commit held speech
        hold.set(False)
        await wait_until(lambda: any(event == "transcript" for event, _ in recorded))
        assert calls == [(960, 16000)]
        hold.set(True)
        await wait_until(lambda: lifetimes == ["open", "closed", "open", "closed"])
        hold.set(False)
        await asyncio.wait_for(transcription_started.wait(), 1)
        hold.set(False, cancel=True)
        await asyncio.wait_for(transcription_cancelled.wait(), 1)
        await wait_until(lambda: sum(event == "hold-ready" for event, _ in recorded) == 3)
        assert sum(event == "transcript" for event, _ in recorded) == 1
        stopped.set()
        await asyncio.wait_for(worker, 1)

    asyncio.run(run())



def test_hold_mode_reads_pipe_controls_and_discards_pcm_when_permission_changes_or_eof(monkeypatch):
    import queue

    async def run():
        lifetimes, recorded = [], []
        commands = queue.Queue()

        class Pipe:
            def isatty(self):
                return False

            def __iter__(self):
                return iter(commands.get, None)

        async def microphone():
            lifetimes.append("open")
            try:
                yield b"\x00\x20" * 480, 16000
                await asyncio.Event().wait()
            finally:
                lifetimes.append("closed")

        args = configure_listener(monkeypatch, microphone)
        args.hold_to_talk = args.stream_pcm = True
        monkeypatch.setattr(sys, "stdin", Pipe())
        monkeypatch.setattr(cli, "_voice_listen_event", lambda event, **fields: recorded.append(event))
        worker = asyncio.create_task(cli._voice_listen_async(args))
        await wait_until(lambda: "hold-ready" in recorded)
        assert not lifetimes
        commands.put('{"type":"stream","enabled":true}')
        commands.put('{"type":"hold","pressed":true}')
        await wait_until(lambda: "audio-chunk" in recorded)
        commands.put('{"type":"stream","enabled":false}')
        await wait_until(lambda: recorded.count("hold-ready") == 2)
        assert lifetimes == ["open", "closed"]
        assert "audio-end" not in recorded and "transcript" not in recorded
        commands.put('{"type":"hold","pressed":true}')
        await wait_until(lambda: recorded.count("listening") == 2)
        commands.put('{"type":"hold","pressed":false}')
        await wait_until(lambda: "transcript" in recorded)
        await wait_until(lambda: recorded.count("hold-ready") == 3)
        assert recorded[-2:] == ["transcript", "hold-ready"]
        commands.put('{"type":"stream","enabled":true}')
        commands.put('{"type":"hold","pressed":true}')
        await wait_until(lambda: recorded.count("audio-start") == 2)
        commands.put(None)  # pipe EOF closes active mic and never flushes cancelled PCM
        assert await asyncio.wait_for(worker, 1) == 0
        assert lifetimes == ["open", "closed"] * 3
        assert "audio-end" not in recorded and recorded.count("transcript") == 1
        assert recorded[-1] == "stopped"

    asyncio.run(run())
