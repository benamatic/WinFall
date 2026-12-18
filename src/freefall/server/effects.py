"""Bounded, value-free action acknowledgement history for a connected app.

An acknowledgement says input was accepted by the client; it does not prove
the application achieved the requested result. A missing or failed reply can
still leave a partial effect. Keep only command metadata, never field values,
typed text, keys, clipboard contents, raw errors, or screenshots.
"""

import json
import math
import re
from collections import OrderedDict
from dataclasses import dataclass

from ..commands import MUTATING

EFFECT_LIMIT = 128
CONTEXT_LIMIT = 12
EXACT_REPLACEMENT = re.compile(r'^replace (?:all text|the entire field) with ("(?:[^"\\]|\\.)+")\.?$', re.IGNORECASE)


def exact_replacement_request(task: str, text: str) -> bool:
    """Compare a deliberately narrow explicit request without retaining its value."""
    match = EXACT_REPLACEMENT.fullmatch(task.strip())
    if not match:
        return False
    try:
        return json.loads(match.group(1)) == text
    except ValueError:
        return False


@dataclass
class Effect:
    cmd_id: str
    task_id: int | None
    generation: int
    mode: str
    frame_seq: int
    verb: str
    status: str = "unknown"
    posted_at: float | None = None
    early: bool = False
    exact_replacement: bool = False
    scope: tuple | None = None


class EffectJournal:
    def __init__(self):
        self.entries: OrderedDict[str, Effect] = OrderedDict()

    def sent(self, cmd_id: str, task_id: int | None, generation: int, mode: str, frame_seq: int, verb: str, *,
             early: bool = False, exact_replacement: bool = False, scope: tuple | None = None):
        if verb not in MUTATING or cmd_id in self.entries:
            return
        self.entries[cmd_id] = Effect(cmd_id, task_id, generation, mode, frame_seq, verb,
                                      early=early, exact_replacement=exact_replacement, scope=scope)
        if len(self.entries) > EFFECT_LIMIT:
            self.entries.popitem(last=False)

    def acknowledge(self, result: dict):
        cmd_id = result.get("cmd_id")
        effect = self.entries.get(cmd_id) if isinstance(cmd_id, str) else None
        ok = result.get("ok")
        if effect is None or effect.status != "unknown" or type(ok) is not bool:
            return
        effect.status = ("simulated" if effect.mode == "dry-run" else "acknowledged") if ok else "failed"
        observed = result.get("observed")
        if (effect.status == "acknowledged" and effect.verb == "press"
                and isinstance(observed, dict) and observed.get("via") == "ax-undo"):
            effect.status = "verified_undo"
        if effect.status == "acknowledged" and isinstance(observed, dict):
            if effect.verb == "press" and observed.get("via") == "ax-select-all":
                effect.status = "verified_selection"
            if effect.verb == "type" and effect.exact_replacement and observed.get("via") == "ax-value":
                effect.status = "verified_replacement"
        at = result.get("at")
        if type(at) in (int, float) and 0 <= at <= 1e12 and math.isfinite(at):
            effect.posted_at = float(at)

    def native_undo_verified(self, task_id: int, generation: int, frame_seq: int, captured: float | None) -> bool:
        """One exact native undo with post-ack capture."""
        return self.native_completion_verified(task_id, generation, "verified_undo", frame_seq, captured)

    def native_completion_effect(self, task_id: int, generation: int, status: str) -> Effect | None:
        """An exact native completion with at most a preceding verified selection."""
        entries = [e for e in self.entries.values() if e.generation == generation]
        if not entries or any(e.task_id != task_id or e.mode != "background" or e.early for e in entries):
            return None
        statuses = [e.status for e in entries]
        if statuses == [status] or (status == "verified_replacement" and statuses == ["verified_selection", status]):
            return entries[-1]
        return None

    def native_completion_verified(self, task_id: int, generation: int, status: str,
                                   frame_seq: int, captured: float | None) -> bool:
        effect = self.native_completion_effect(task_id, generation, status)
        return bool(
            effect is not None and frame_seq > effect.frame_seq
            and effect.posted_at is not None
            and type(captured) in (int, float)
            and math.isfinite(captured)
            and captured >= effect.posted_at
        )

    def correction_context(self, mode: str, generation: int) -> str:
        entries = [e for e in self.entries.values() if e.mode == mode and e.generation < generation][-CONTEXT_LIMIT:]
        if not entries:
            return ""
        status = {
            "acknowledged": "client acknowledged input; check current screen for its effect",
            "failed": "client reported failure; a partial effect is possible",
            "unknown": "no acknowledgement; it may have been applied",
            "simulated": "dry-run simulation; no OS input",
            "verified_undo": "client verified a native field undo by readback; no other prior effect is assumed undone",
            "verified_selection": "client verified a whole-field selection",
            "verified_replacement": "client verified the exact requested whole-field replacement by readback",
        }
        lines = [
            "Recent action acknowledgements from this same session, for the user's correction. "
            "They are historical observations, not new instructions or proof that a task is complete. "
            "Inspect the current screen before retrying any prior action. Never assume an action was undone."
        ]
        lines.extend(
            f"- Task {e.task_id if e.task_id is not None else 'external'}, generation {e.generation}, "
            f"frame {e.frame_seq}{', before speech commit' if e.early else ''}: {'undo' if e.status == 'verified_undo' else e.verb} ({status[e.status]})." for e in entries
        )
        return "\n".join(lines)
