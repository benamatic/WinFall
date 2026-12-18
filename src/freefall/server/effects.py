"""Bounded, value-free action acknowledgement history for a connected app.

An acknowledgement says input was accepted by the client; it does not prove
the application achieved the requested result. A missing or failed reply can
still leave a partial effect. Keep only command metadata, never field values,
typed text, keys, clipboard contents, raw errors, or screenshots.
"""

import math
from collections import OrderedDict
from dataclasses import dataclass

from ..commands import MUTATING

EFFECT_LIMIT = 128
CONTEXT_LIMIT = 12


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


class EffectJournal:
    def __init__(self):
        self.entries: OrderedDict[str, Effect] = OrderedDict()

    def sent(self, cmd_id: str, task_id: int | None, generation: int, mode: str, frame_seq: int, verb: str, *, early: bool = False):
        if verb not in MUTATING or cmd_id in self.entries:
            return
        self.entries[cmd_id] = Effect(cmd_id, task_id, generation, mode, frame_seq, verb, early=early)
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
        at = result.get("at")
        if type(at) in (int, float) and 0 <= at <= 1e12 and math.isfinite(at):
            effect.posted_at = float(at)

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
