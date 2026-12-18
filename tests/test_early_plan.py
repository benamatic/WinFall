import asyncio

import pytest

from brain_host import as_brain_host
from freefall.commands import parse_line
from freefall.providers.fake import FakeProvider
from freefall.server.early_plan import EarlyPlan, complete_clause, scroll_direction, scroll_vector
from test_early_stt import CountingSTT, quiet, voiced
from test_server import HEADER, ack, client, send, until


def test_partial_clause_and_early_effect_allowlist():
    assert complete_clause("Scroll the view down to the next section.")
    assert complete_clause("Change the name field to bluebird.")
    assert not complete_clause("Change the field to.")
    assert not complete_clause("Scroll the view down and")
    assert scroll_direction("Scroll the view down to the next section.") == 1
    assert scroll_direction("Do not scroll down.") == 0
    assert scroll_direction("Scroll down or up.") == 0
    assert scroll_vector("Scroll the worksheet to the right.") == (1, 0)
    assert scroll_vector("Scroll left then down.") == (0, 0)
    assert scroll_vector("Scroll left unless the pane is locked.") == (0, 0)

    async def run():
        valid = True
        plan = EarlyPlan("Scroll the view down.", "background", True, lambda: valid)
        scroll = parse_line("scroll 20 20 0 120")
        assert await plan.dispatch(scroll)
        assert plan.permitted(scroll)
        assert not plan.permitted(parse_line('type "secret"'))
        assert not plan.permitted(parse_line("scroll 20 20 0 -120"))
        assert not plan.permitted(parse_line("scroll 20 20 0 5000"))
        plan.sent = True
        blocked = asyncio.create_task(plan.dispatch(parse_line('type "fixture"')))
        await asyncio.sleep(0)
        assert not blocked.done()
        plan.commit()
        assert await blocked
        assert plan.permitted(parse_line('type "fixture"'))

        plan = EarlyPlan("Scroll the worksheet left.", "background", True, lambda: valid)
        scroll_left = parse_line("scroll 20 20 -120 0")
        assert await plan.dispatch(scroll_left)
        assert plan.permitted(scroll_left)
        assert not plan.permitted(parse_line("scroll 20 20 120 0"))
        assert not plan.permitted(parse_line("scroll 20 20 -120 120"))
        assert not plan.permitted(parse_line("scroll 20 20 -840 0"))
        assert not EarlyPlan("Scroll the worksheet left.", "drive", True, lambda: valid).eligible_effect(scroll_left)
        assert not EarlyPlan("Scroll the worksheet left.", "background", False, lambda: valid).eligible_effect(scroll_left)

        plan = EarlyPlan("Show me the toolbar.", "guide", True, lambda: valid)
        mark = parse_line('point 20 20 "toolbar"')
        assert await plan.dispatch(mark)
        assert plan.permitted(mark)
        valid = False
        assert not plan.permitted(mark)
        waiting = asyncio.create_task(plan.dispatch(parse_line("click 20 20")))
        await asyncio.sleep(0)
        plan.abort()
        assert not await waiting
        assert not plan.permitted(mark)

    asyncio.run(run())


async def partial(ws):
    await ws.send(HEADER.pack(2, 0, 1) + voiced(600))
    await ws.send(HEADER.pack(2, 0, 2) + quiet(400))
    await asyncio.sleep(0.05)
    await ws.send(HEADER.pack(2, 0, 3) + quiet(180))


@pytest.mark.parametrize(("transcript", "line"), [
    ("Scroll the view down to the next section.", "scroll 64 48 0 120"),
    ("Scroll the worksheet right to see more columns.", "scroll 64 48 120 0"),
])
def test_real_planner_scrolls_before_commit_and_identical_final_uses_same_generation(monkeypatch, transcript, line):
    as_brain_host(monkeypatch, "windows")
    planner = FakeProvider(script=f'{line}\ndone "scrolled"\n')
    stt = CountingSTT(transcript)
    monkeypatch.setattr("freefall.server.session.get_provider", lambda *_: planner)
    monkeypatch.setattr("freefall.server.session.make_stt", lambda *_: stt)

    async def run():
        async with client("background", platform="windows", target_app="FixtureApp") as (ws, s):
            s.cfg.provider, s.cfg.stt, s.cfg.stt_early = "chatgpt:gpt-6-luna", "parakeet:v3", "on"
            await partial(ws)
            command = (await until(ws, "computer.commands"))["cmds"][0]
            assert command["line"] == line
            assert s.early_plan is not None and s.early_plan.sent and not s.early_plan.committed
            effect = s.effects.entries[command["cmd_id"]]
            assert effect.early and effect.status == "unknown"
            before = s.generation
            await ack(ws, command)
            await asyncio.sleep(0.05)
            assert s.early_plan.acknowledged
            await send(ws, "input.audio.end")
            await until(ws, "computer.label.updated", label="Speech committed")
            assert s.generation == before and len(s.tasks.list()) == 1
            assert len(planner.calls) == 1

    asyncio.run(run())


def test_unsafe_provisional_input_waits_and_resumed_speech_cancels_generation(monkeypatch):
    as_brain_host(monkeypatch, "windows")
    planner = FakeProvider(script='type "premature"\ndone "typed"\n')
    stt = CountingSTT("Change the name field to bluebird.")
    monkeypatch.setattr("freefall.server.session.get_provider", lambda *_: planner)
    monkeypatch.setattr("freefall.server.session.make_stt", lambda *_: stt)

    async def run():
        async with client("background", platform="windows", target_app="FixtureApp") as (ws, s):
            s.cfg.provider, s.cfg.stt, s.cfg.stt_early = "chatgpt:gpt-6-luna", "parakeet:v3", "on"
            await partial(ws)
            await until(ws, "task.updated", state="active")
            await asyncio.sleep(0.1)
            assert planner.calls and s.early_plan is not None and not s.early_plan.sent
            assert not s.effects.entries
            old = s.current
            await ws.send(HEADER.pack(2, 0, 4) + voiced(90))
            await until(ws, "computer.label.updated", label="Steering")
            await until(ws, "task.updated", state="stopped")
            assert old in s.stopped and s.early_plan.aborted and s.audio
            assert not s.effects.entries
            await send(ws, "computer.input.nack", scope="escape", cmd_ids=[], released=[])
            await until(ws, "computer.label.updated", label="Paused")

    asyncio.run(run())
