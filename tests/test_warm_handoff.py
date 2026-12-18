"""Local warm-up moves CLI discovery ahead of a configured planner request."""

import asyncio
import threading
from unittest.mock import AsyncMock

from freefall.config import Config
from freefall.providers import chatgpt
from freefall.server import session as server
from freefall.server.session import HEADER, Session
from test_chatgpt_provider import FRAME, MSGS, MemoryTransport, fake_codex, note


async def turn(t):
    await t.from_codex.put({"id": 7, **note("item/tool/call", callId="c", tool="freefall_commands",
                                              arguments={"lines": ['done "ok"']})})
    await t.from_codex.put(note("turn/completed", turn={"id": "U", "status": "completed"}))


async def complete(provider):
    return "".join([str(line) async for line in provider.stream(MSGS, images=[FRAME])])


def test_prepared_instance_avoids_second_cli_discovery_before_first_command(monkeypatch):
    async def run():
        transport = MemoryTransport()
        peer = asyncio.create_task(fake_codex(transport, turn))
        discoveries, built = [], []

        def launch(path):
            discoveries.append(path)
            return [path, "app-server"]

        def provider(spec, cfg):
            p = chatgpt.ChatGPTProvider("gpt-6-luna", codex_bin="fixture-codex",
                                        transport_factory=lambda *_: transport)
            built.append(p)
            return p

        monkeypatch.setattr(chatgpt, "launch_argv", launch)
        monkeypatch.setattr(server, "get_provider", provider)
        s = Session(Config(provider="chatgpt:gpt-6-luna"), ws=object())
        try:
            s.prepare_provider()
            await s.warming
            assert len(discoveries) == len(built) == 1
            assert not any(m.get("method") in {"thread/start", "turn/start"} for m in transport.sent)
            assert s.task_provider(s.cfg.provider) is built[0]
            assert await complete(built[0]) == 'done "ok"\n'
            assert len(discoveries) == 1
            # A typed request with no prepared provider still performs fresh discovery.
            fresh = s.task_provider(s.cfg.provider)
            assert fresh is not built[0]
            assert await complete(fresh) == 'done "ok"\n'
            assert len(discoveries) == 2
            assert sum(m.get("method") == "turn/start" for m in transport.sent) == 2
        finally:
            s.tasks.close()
            peer.cancel()
            await chatgpt.close_all()

    asyncio.run(run())


def test_first_task_during_warm_discovery_shares_one_probe(monkeypatch):
    async def run():
        transport = MemoryTransport()
        peer = asyncio.create_task(fake_codex(transport, turn))
        discoveries = []
        release = threading.Event()
        entered = threading.Event()

        def launch(path):
            discoveries.append(path)
            entered.set()
            if not release.wait(2):
                raise RuntimeError("test discovery not released")
            return [path, "app-server"]

        monkeypatch.setattr(chatgpt, "launch_argv", launch)
        monkeypatch.setattr(server, "get_provider", lambda *_: chatgpt.ChatGPTProvider(
            "gpt-6-luna", codex_bin="fixture-codex", transport_factory=lambda *_: transport))
        s = Session(Config(provider="chatgpt:gpt-6-luna"), ws=object())
        try:
            s.prepare_provider()
            assert await asyncio.to_thread(entered.wait, 1)
            task = asyncio.create_task(complete(s.task_provider(s.cfg.provider)))
            await asyncio.sleep(0.02)
            assert len(discoveries) == 1 and not task.done()
            release.set()
            assert await task == 'done "ok"\n'
            await s.warming
            assert len(discoveries) == 1
            assert sum(m.get("method") == "initialize" for m in transport.sent) == 1
        finally:
            release.set()
            s.tasks.close()
            peer.cancel()
            await chatgpt.close_all()

    asyncio.run(run())


def test_windows_voice_onsets_prepare_at_most_one_unclaimed_instance_and_expire_old(monkeypatch):
    async def run():
        built = []

        def provider(spec, cfg):
            p = AsyncMock()
            built.append(p)
            return p

        monkeypatch.setattr(server, "get_provider", provider)
        s = Session(Config(provider="chatgpt:gpt-6-luna"), ws=object())
        s.platform, s.owner = "windows", True
        try:
            s.media(HEADER.pack(2, 0, 1) + b"\0\0")
            await s.warming
            s.media(HEADER.pack(2, 0, 2) + b"\0\0")
            assert len(built) == 1
            s.drop_audio()
            s.media(HEADER.pack(2, 0, 3) + b"\0\0")
            assert s.task_provider(s.cfg.provider) is built[0]
            s.drop_audio()
            s.media(HEADER.pack(2, 0, 4) + b"\0\0")
            await s.warming
            assert len(built) == 2
            spec, item, started = s._prepared_provider
            s._prepared_provider = (spec, item, started - server.PREPARED_PROVIDER_MAX_AGE_S - 1)
            assert s.task_provider(s.cfg.provider) is built[2]
            assert all(p.warm.await_count <= 1 for p in built)
        finally:
            s.drop_audio()
            if s.warming and not s.warming.done():
                await s.warming
            s.tasks.close()

    asyncio.run(run())
