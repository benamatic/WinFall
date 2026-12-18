"""Live Windows command admissions are paced per session, without OS input."""

import asyncio
from unittest.mock import AsyncMock

import pytest

from freefall.brain.loop import STOPPED_BEFORE_SEND
from freefall.commands import parse_line
from freefall.config import Config
from freefall.server.dispatch import WireSink
from freefall.server.session import Session
from freefall.types import Frame
from test_inspect_never_aborts import jpeg


def session(rate=60, mode="background"):
    s = Session(Config(provider="fake"), ws=object())
    s.platform, s.owner = "windows", True
    s.modes, s.mode, s.consent = {"dry-run", "guide", "background", "drive"}, mode, True
    s.action_rate_per_minute = rate
    s.emit = AsyncMock()
    s.ring.push(Frame(jpeg("white"), 400, 300, s.clock.now()))
    posted = []

    async def request(key, kind, timeout, **data):
        posted.append((s.clock.now(), data["cmds"][0]["line"], s.generation))
        return {"ok": True}

    s.request = request
    return s, posted


async def execute(s, line, *, sink=None, frame=None):
    s.serial += 1
    s.cmd_id = str(s.serial)
    return await (sink or WireSink(s)).execute(parse_line(line), frame or s.ring.newest())


@pytest.mark.parametrize("rate", [60, 120])
def test_action_admissions_span_generations_and_exempt_release_and_information(rate):
    async def run():
        s, posted = session(rate)
        try:
            await execute(s, "click 20 20")
            first, _, first_generation = posted[0]
            admitted = s.last_action_admitted
            s.generation += 1  # new brain/task/correction does not reset the session slot
            await execute(s, 'say "working"')
            await execute(s, "release mouse")
            assert s.last_action_admitted == admitted
            assert posted[-1][0] - first < 0.25
            await execute(s, "press a")
            second, _, second_generation = posted[-1]
            assert second_generation > first_generation
            assert second - first >= 60 / rate - 0.01
            assert second - first < 60 / rate + 0.4
        finally:
            s.tasks.close()

    asyncio.run(run())


@pytest.mark.parametrize("data,owner,expected", [
    ({}, True, 60),
    ({"action_rate_per_minute": 60}, False, 60),
    ({"action_rate_per_minute": 120}, True, 120),
    ({"action_rate_per_minute": 120}, False, None),
    ({"action_rate_per_minute": 300}, True, None),
    ({"action_rate_per_minute": "120"}, True, None),
    ({"action_rate_per_minute": True}, True, None),
])
def test_action_rate_session_settings_are_bounded_and_owner_verified(data, owner, expected):
    async def run():
        s = Session(Config(provider="fake"), ws=object())
        s.owner, s.emit = owner, AsyncMock()
        try:
            if expected is None:
                with pytest.raises(ValueError, match="(?:action_rate_per_minute|120 actions per minute)"):
                    await s.create({"platform": "windows", **data})
                assert s.action_rate_per_minute == 60
            else:
                await s.create({"platform": "windows", **data})
                assert s.action_rate_per_minute == expected
        finally:
            s.tasks.close()

    asyncio.run(run())


@pytest.mark.parametrize("change", ["generation", "stop_epoch", "stop", "hold", "frame", "consent"])
def test_waiting_action_rechecks_generation_stop_frame_and_consent(change):
    async def run():
        s, posted = session(120, mode="drive")
        try:
            s.last_action_admitted = s.clock.now()
            sink = WireSink(s)
            interrupted = False
            sink.stopping = lambda: interrupted
            task = asyncio.create_task(execute(s, "click 20 20", sink=sink))
            await asyncio.sleep(0.05)
            assert not task.done() and not posted
            if change == "generation":
                s.generation += 1
            elif change == "stop_epoch":
                s.stop_epoch += 1
            elif change == "stop":
                interrupted = True
            elif change == "hold":
                s.note_frames_held("capture held")
            elif change == "frame":
                s.ring.push(Frame(jpeg("black"), 400, 300, s.clock.now()))
            elif change == "consent":
                s.consent = False
            result = await asyncio.wait_for(task, 1)
            assert not posted and not s.effects.entries
            if change in {"generation", "stop_epoch", "stop"}:
                assert result.error == STOPPED_BEFORE_SEND and s.clock.now() < 0.35
            elif change == "hold":
                assert "held" in result.error
            elif change == "frame":
                assert result.error == "stale_target"
            else:
                assert result.error == "mode_unavailable"
        finally:
            s.tasks.close()

    asyncio.run(run())


def test_dry_run_does_not_consume_live_session_admission():
    async def run():
        s, posted = session(mode="dry-run")
        try:
            await execute(s, "click 20 20")
            await execute(s, "click 20 20")
            assert len(posted) == 2 and s.last_action_admitted is None
            s.mode = "background"
            await execute(s, "click 20 20")
            assert s.last_action_admitted is not None
        finally:
            s.tasks.close()

    asyncio.run(run())
