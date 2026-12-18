import asyncio

from brain_host import as_brain_host
from freefall.providers.fake import FakeProvider
from freefall.server.effects import CONTEXT_LIMIT, EFFECT_LIMIT, EffectJournal
from test_server import HEADER, ack, client, send, until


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
