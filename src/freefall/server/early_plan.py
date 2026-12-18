"""One provisional planning generation for a complete speech pause.

The model can reason immediately. Actual pre-commit effects are deliberately
limited to a single bounded, explicit-direction private Background scroll or
one nonmutating Guide mark. The final transcript lifts the gate only when it
matches this generation. Renewed speech cancels it rather than replaying it.
"""

import asyncio
import re

_START = re.compile(
    r"^(?:please\s+)?(?:scroll|move|go|show|find|look|highlight|point|change|replace|set|open|turn|read|tell|"
    r"select|edit|write|type|click|make|what|where|how|can you|could you)\b", re.IGNORECASE
)
_TRAILING = re.compile(r"\b(?:and|or|but|then|to|the|a|an|of|with|from|for|in|on|at|into|if|because)\b$", re.IGNORECASE)
_NEGATION = re.compile(r"\b(?:not|never|avoid|don't|do not|unless|if|except|instead|actually|wait|stop)\b", re.IGNORECASE)
_GUIDE_MARKS = {"point_at", "el_point", "highlight", "box", "circle", "arrow"}


def complete_clause(text: str) -> bool:
    text = text.strip()
    body = text.rstrip(".!?").strip()
    return (bool(text) and text[-1] in ".!?" and len(body.split()) >= 3
            and bool(_START.match(body)) and not _TRAILING.search(body))


def scroll_vector(text: str) -> tuple[int, int]:
    """Only a single explicitly requested axis and direction can act early."""
    if not re.match(r"^(?:please\s+)?scroll\b", text.strip(), re.IGNORECASE) or _NEGATION.search(text):
        return (0, 0)
    directions = set(re.findall(r"\b(up|down|left|right)\b", text.lower()))
    if len(directions) != 1:
        return (0, 0)
    return {"up": (0, -1), "down": (0, 1), "left": (-1, 0), "right": (1, 0)}[directions.pop()]


def scroll_direction(text: str) -> int:
    """Up=-1, down=1, or zero when no vertical scroll is eligible."""
    return scroll_vector(text)[1]


class EarlyPlan:
    def __init__(self, text, mode, private, valid):
        self.text = text
        self.mode = mode
        self.private = private
        self.valid = valid
        self.direction = scroll_vector(text)
        self.committed = False
        self.aborted = False
        self.claimed = False
        self.sent = False
        self.acknowledged = False
        self.boundary = asyncio.Event()

    def eligible_effect(self, cmd) -> bool:
        if self.mode == "guide" and self.private:
            return cmd.verb in _GUIDE_MARKS
        if self.mode != "background" or not self.private or cmd.verb != "scroll" or self.direction == (0, 0):
            return False
        dx, dy = cmd.args.get("dx"), cmd.args.get("dy")
        if type(dx) is not int or type(dy) is not int:
            return False
        horizontal, vertical = self.direction
        if horizontal:
            return dy == 0 and 0 < dx * horizontal <= 720
        return dx == 0 and 0 < dy * vertical <= 720

    async def dispatch(self, cmd) -> bool:
        if self.committed:
            return not self.aborted
        if not self.aborted and not self.claimed and self.valid() and self.eligible_effect(cmd):
            self.claimed = True
            return True
        await self.boundary.wait()
        return self.committed and not self.aborted

    def permitted(self, cmd) -> bool:
        return not self.aborted and (self.committed or (
            self.claimed and not self.sent and self.valid() and self.eligible_effect(cmd)
        ))

    def commit(self):
        if not self.aborted:
            self.committed = True
            self.boundary.set()

    def abort(self):
        self.aborted = True
        self.boundary.set()
