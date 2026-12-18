"""Paced generated PCM through the actual local listener and an owner-proved
brain session. STT/planning are deterministic fixtures; command ack is simulated.
"""
import asyncio
import base64
import time

from brain_host import as_brain_host
from freefall import cli
from freefall.providers.fake import FakeProvider
from test_early_stt import CountingSTT, quiet, voiced
from test_server import HEADER, ack, client, send, until
from test_voice_listen import configure_listener


def test_paced_local_voice_to_first_private_command(monkeypatch):
    as_brain_host(monkeypatch, "windows")
    marks = {}
    line = "scroll 64 48 0 120"

    async def microphone():
        chunks = [quiet(30, 16000)] * 12 + [voiced(30, 16000)] * 20 + [quiet(30, 16000)] * 40
        for i, chunk in enumerate(chunks):
            await asyncio.sleep(0.03)
            if i == 12:
                marks["pcm-voice-start"] = time.perf_counter()
            yield chunk, 16000

    args = configure_listener(monkeypatch, microphone)
    args.stream_pcm = True
    planner = FakeProvider(script=f'{line}\ndone "scrolled"\n')

    class InstrumentedSTT(CountingSTT):
        async def transcribe(self, pcm, rate):
            marks.setdefault("partial-start", time.perf_counter())
            text = await super().transcribe(pcm, rate)
            marks.setdefault("partial-ready", time.perf_counter())
            return text

    stt = InstrumentedSTT("Scroll the view down to the next section.")
    monkeypatch.setattr("freefall.server.session.get_provider", lambda *_: planner)
    monkeypatch.setattr("freefall.server.session.make_stt", lambda *_: stt)

    async def run():
        queue = asyncio.Queue()

        def listener_event(event, **fields):
            if event in ("speech-start", "audio-start", "audio-end"):
                marks[event] = time.perf_counter()
            queue.put_nowait((event, fields))

        monkeypatch.setattr(cli, "_voice_listen_event", listener_event)

        async with client("background", platform="windows", target_app="FixtureApp") as (ws, session):
            session.cfg.provider, session.cfg.stt, session.cfg.stt_early = "chatgpt:gpt-6-luna", "parakeet:v3", "on"

            async def bridge():
                seq = 0
                while True:
                    event, fields = await queue.get()
                    if event == "audio-chunk":
                        seq += 1
                        await ws.send(HEADER.pack(2, 0, seq) + base64.b64decode(fields["pcm"]))
                    elif event == "audio-end":
                        await send(ws, "input.audio.end")
                    elif event == "stopped":
                        return

            listener = asyncio.create_task(cli._voice_listen_async(args, initial_streaming=True))
            forward = asyncio.create_task(bridge())
            try:
                command = (await until(ws, "computer.commands"))["cmds"][0]
                marks["command-admitted"] = time.perf_counter()
                assert command["line"] == line
                assert session.early_plan is not None and session.early_plan.sent
                assert not session.early_plan.committed
                await ack(ws, command)
                while not session.early_plan.acknowledged:
                    await asyncio.sleep(0.001)
                marks["fixture-ack"] = time.perf_counter()
                assert await listener == 0
                await forward
                await until(ws, "computer.label.updated", label="Speech committed")
                assert len(planner.calls) == 1
            finally:
                listener.cancel()
                forward.cancel()
                await asyncio.gather(listener, forward, return_exceptions=True)

    asyncio.run(run())
    start = marks["pcm-voice-start"]
    print("paced fixture elapsed ms:", {k: round((v - start) * 1000, 2) for k, v in marks.items()})
    assert marks["speech-start"] < marks["partial-ready"] < marks["command-admitted"] < marks["audio-end"]
