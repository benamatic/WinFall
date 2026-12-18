import asyncio
from types import SimpleNamespace
from unittest.mock import Mock

import pytest
from brain_host import as_brain_host
from freefall.capture.ring import FrameRing
from freefall.commands import parse_line
from freefall.decide.local import LocalDecider
from freefall.providers.fake import FakeProvider
from freefall.server.dispatch import SessionBrain, capture_scope, stale
from freefall.server.effects import CONTEXT_LIMIT, EFFECT_LIMIT, EffectJournal, exact_replacement_request
from freefall.types import Frame
from test_server import HEADER, ack, client, send, until


def test_native_undo_proof_requires_one_current_background_effect_and_post_ack_capture():
    journal = EffectJournal()
    journal.sent("undo", 11, 2, "background", 8, "press")
    assert not journal.native_undo_verified(11, 2, 9, 3.0)
    journal.acknowledge({"cmd_id": "undo", "ok": True, "at": 2.5, "observed": {"via": "ax-undo"}})
    assert journal.native_undo_verified(11, 2, 9, 3.0)
    assert not journal.native_undo_verified(11, 2, 8, 3.0)
    assert not journal.native_undo_verified(11, 2, 9, 2.0)
    assert not journal.native_undo_verified(11, 2, 9, None)
    assert not journal.native_undo_verified(12, 2, 9, 3.0)
    assert not journal.native_undo_verified(11, 3, 9, 3.0)
    journal.sent("additional-effect", 11, 2, "background", 9, "type")
    assert not journal.native_undo_verified(11, 2, 10, 3.0)


def test_native_exact_replacement_requires_matching_explicit_text_and_readback():
    assert exact_replacement_request('Replace all text with "exact fixture".', "exact fixture")
    assert exact_replacement_request('Replace the entire field with "exact fixture"', "exact fixture")
    assert not exact_replacement_request('Replace all text with "exact fixture"', "other fixture")
    assert not exact_replacement_request('Append "exact fixture"', "exact fixture")
    assert not exact_replacement_request('Replace all text with "exact fixture" then click Send', "exact fixture")
    journal = EffectJournal()
    journal.sent("select", 10, 4, "background", 1, "press")
    journal.acknowledge({"cmd_id": "select", "ok": True, "at": 1.0, "observed": {"via": "ax-select-all"}})
    journal.sent("write", 10, 4, "background", 2, "type", exact_replacement=True)
    journal.acknowledge({"cmd_id": "write", "ok": True, "at": 2.0, "observed": {"via": "ax-value"}})
    assert journal.native_completion_verified(10, 4, "verified_replacement", 3, 2.1)
    assert not journal.native_completion_verified(10, 4, "verified_replacement", 2, 2.1)
    assert not journal.native_completion_verified(10, 4, "verified_replacement", 3, 1.9)
    assert not journal.native_completion_verified(9, 4, "verified_replacement", 3, 2.1)
    for mode, exact, ok, via in (
        ("dry-run", True, True, "ax-value"),
        ("background", False, True, "ax-value"),
        ("background", True, False, "ax-value"),
        ("background", True, True, "input"),
    ):
        journal = EffectJournal()
        journal.sent("value", 10, 4, mode, 2, "type", exact_replacement=exact)
        journal.acknowledge({"cmd_id": "value", "ok": ok, "at": 2.0, "observed": {"via": via}})
        assert not journal.native_completion_verified(10, 4, "verified_replacement", 3, 2.1)


def test_session_completion_requires_current_private_capture_and_skips_new_mutations():
    meta = {"meta_received": True, "region": [0, 0, 100, 100], "hold_generation": 1, "captured": 1.0}
    ring = FrameRing()
    before = ring.push(Frame(b"fixture", 100, 100, 1.0, meta=dict(meta)), seq=4)
    brain = object.__new__(SessionBrain)
    journal = EffectJournal()
    s = SimpleNamespace(platform="windows", owner=True, private_capture=True, mode="background", current=9,
                        generation=3, effects=journal, ring=ring, frame_hold=Mock(return_value=None))
    brain.executor = SimpleNamespace(s=s)
    brain.task = 'Replace all text with "fixture"'
    brain.decider = LocalDecider()
    brain._releasing = False
    brain._not_run = Mock()
    brain.feedback = []
    journal.sent("write", 9, 3, "background", 4, "type", exact_replacement=True, scope=capture_scope(before))
    journal.acknowledge({"cmd_id": "write", "ok": True, "at": 2.0, "observed": {"via": "ax-value"}})
    assert not brain._native_completion(before)
    additional = parse_line('type "fixture"')
    asyncio.run(brain._dispatch(additional, None, before))
    brain._not_run.assert_called_once_with(additional)
    after = ring.push(Frame(b"fixture", 100, 100, 2.1, meta={**meta, "captured": 2.1}), seq=5)
    assert brain._native_completion(after)
    s.frame_hold.return_value = ("held", 2.2)
    assert not brain._native_completion(after)
    s.frame_hold.return_value = None
    s.private_capture = False
    assert not brain._native_completion(after)
    s.private_capture = True
    moved = ring.push(Frame(b"fixture", 100, 100, 2.3, meta={**meta, "captured": 2.3, "region": [10, 10, 100, 100]}), seq=6)
    assert not brain._native_completion(after)
    assert not brain._native_completion(moved)


def test_coordinate_dispatch_refuses_changed_capture_mapping_even_inside_grace():
    old = Frame(b"fixture", 100, 100, 1.0, meta={"display": 1, "region": [0, 0, 100, 100]})
    moved = Frame(b"fixture", 100, 100, 1.1, meta={"display": 1, "region": [10, 0, 100, 100]})
    assert stale(parse_line("click 20 20"), old, moved, 1.1, windows_scope=True)
    assert not stale(parse_line("click 20 20"), old, moved, 1.1)
    assert not stale(parse_line("inspect 20 20 15 15"), old, moved, 1.1, windows_scope=True)


@pytest.mark.parametrize(("platform", "expected"), [("windows", None), ("macos", 0.5)])
def test_mcp_local_completion_cannot_take_caller_field_proof(platform, expected, monkeypatch):
    as_brain_host(monkeypatch, platform)
    async def run():
        async with client("background", platform=platform, target_app="FixtureApp") as (_, s):
            s.cfg.decider = "local"
            answers = await s.call(
                "decide", questions=[{"name": "step_done", "kind": "predicate", "instructions": "Done?"}],
                state={"native_completion": True},
            )
            assert answers[0]["probability"] == expected
    asyncio.run(run())


def test_effect_history_is_bounded_value_free_and_deduplicated():
    journal = EffectJournal()
    journal.sent("first", 1, 1, "background", 4, "type", early=True)
    journal.acknowledge({"cmd_id": "first", "ok": True, "at": 2.5,
                         "observed": {"value": "SECRET_VALUE"}})
    journal.acknowledge({"cmd_id": "first", "ok": False, "error": "SECRET_ERROR"})
    journal.sent("failed", 1, 1, "background", 5, "press")
    journal.acknowledge({"cmd_id": "failed", "ok": False, "error": "SECRET_ERROR"})
    journal.sent("unknown", 1, 1, "background", 6, "click")
    journal.sent("native-undo", 1, 1, "background", 6, "press")
    journal.acknowledge({"cmd_id": "native-undo", "ok": True, "observed": {"via": "ax-undo"}})
    journal.sent("dry", 2, 2, "dry-run", 7, "type")
    journal.acknowledge({"cmd_id": "dry", "ok": True})
    journal.sent("not-an-effect", 2, 2, "background", 8, "say")
    context = journal.correction_context("background", 2)
    assert "frame 4, before speech commit: type (client acknowledged input" in context
    assert "press (client reported failure; a partial effect is possible)" in context
    assert "click (no acknowledgement; it may have been applied)" in context
    assert "undo (client verified a native field undo by readback; no other prior effect is assumed undone)" in context
    assert "SECRET" not in context and "SECRET" not in repr(journal.entries)
    assert journal.entries["first"].status == "acknowledged"
    assert journal.entries["first"].posted_at == 2.5
    assert "dry-run simulation" in journal.correction_context("dry-run", 3)
    assert "not-an-effect" not in journal.entries
    for i in range(EFFECT_LIMIT + 5):
        journal.sent(f"id-{i}", 3, 3, "background", i, "scroll")
    assert len(journal.entries) == EFFECT_LIMIT and "first" not in journal.entries
    journal.acknowledge({"cmd_id": "first", "ok": True})
    assert "first" not in journal.entries
    assert journal.correction_context("background", 4).count("\n- ") == CONTEXT_LIMIT


def test_acknowledged_and_unconfirmed_effects_reach_the_next_correction_planner(monkeypatch):
    as_brain_host(monkeypatch, "windows")
    planner = FakeProvider(script='done "checked"\n')
    monkeypatch.setattr("freefall.server.session.get_provider", lambda *_: planner)

    async def run():
        async with client("background", platform="windows", target_app="FixtureApp") as (ws, s):
            s.cfg.provider = "chatgpt:gpt-6-luna"
            await send(ws, "input.text.append", text="scroll down")
            command = (await until(ws, "computer.commands"))["cmds"][0]
            entry = s.effects.entries[command["cmd_id"]]
            assert entry.status == "unknown" and entry.generation == 1 and entry.frame_seq == command["frame_seq"]
            await ack(ws, command)
            await until(ws, "task.updated", state="done")
            assert entry.status == "acknowledged"
            s.effects.sent("late-old", entry.task_id, entry.generation, "background", entry.frame_seq, "type")
            s.effects.sent("unknown-old", entry.task_id, entry.generation, "background", entry.frame_seq, "click")
            # A late result no longer resolves the current planner's future,
            # but still updates its own old generation's journal entry.
            await s.receive('{"type":"computer.command.results","data":{"results":[{"cmd_id":"late-old",'
                            '"ok":false,"error":"SECRET_TEXT"}]}}')
            s.media(HEADER.pack(2, 0, 1) + b"\x00\x00")
            onset = s.speech_onset_frame
            assert onset == s.ring.newest().seq
            s.drop_audio()
            assert s.speech_onset_frame is None
            await s.start("Correct the view from its current state", user=True, correction=True, speech_onset=onset)
            done = (await until(ws, "computer.commands"))["cmds"][0]
            assert done["line"] == 'done "checked"'
            await ack(ws, done)
            await until(ws, "task.updated", state="done")
            prompt = "\n".join(m.content for m in planner.calls[0]["messages"])
            assert "Recent action acknowledgements from this same session" in prompt
            assert f"Speech began when approved frame {onset} was current" in prompt
            assert "scroll (client acknowledged input" in prompt
            assert "type (client reported failure; a partial effect is possible)" in prompt
            assert "click (no acknowledgement; it may have been applied)" in prompt
            assert "SECRET_TEXT" not in prompt
            assert s.generation == 2

    asyncio.run(run())
