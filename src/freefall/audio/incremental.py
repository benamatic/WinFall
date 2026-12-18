"""Bounded, coalesced speech hypotheses while an utterance is still arriving.

Hypotheses are presentation/planning data, not a committed user request.
Only a final transcript or a separate verified low-risk intent gate may act.
"""

from __future__ import annotations

import asyncio
import re
from dataclasses import dataclass
from typing import Callable

from .utterance import clean_transcript


@dataclass(frozen=True)
class SpeechPartial:
    revision: int
    text: str
    stable: str
    audio_seconds: float


def stable_prefix(previous: str, current: str) -> str:
    """Words independently reproduced by two consecutive recognition passes."""
    old, new = previous.split(), current.split()

    def key(word: str) -> str:
        return re.sub(r"^[\W_]+|[\W_]+$", "", word.casefold())

    count = 0
    for left, right in zip(old, new):
        if not key(left) or key(left) != key(right):
            break
        count += 1
    return " ".join(new[:count])


class IncrementalTranscriber:
    """At most one ASR job, on a growing recording, with late results ignored."""

    def __init__(self, stt, rate: int, publish: Callable[[SpeechPartial], None],
                 *, minimum_s: float = 0.8, interval_s: float = 0.6):
        self.stt = stt
        self.rate = rate
        self.publish = publish
        self.minimum_samples = int(minimum_s * rate)
        self.interval_samples = int(interval_s * rate)
        self._last_samples = 0
        self._previous = ""
        self._revision = 0
        self._closed = False
        self._task: asyncio.Task | None = None

    def offer(self, sample_count: int, snapshot: Callable[[], bytes]) -> bool:
        if (self._closed or sample_count < self.minimum_samples
                or sample_count - self._last_samples < self.interval_samples
                or self._task is not None and not self._task.done()):
            return False
        pcm = snapshot()
        self._last_samples = sample_count
        self._task = asyncio.create_task(self._recognize(pcm, sample_count))
        return True

    async def _recognize(self, pcm: bytes, samples: int) -> None:
        try:
            text = clean_transcript(await self.stt.transcribe(pcm, self.rate))
        except Exception:
            return
        if self._closed or not text:
            return
        self._revision += 1
        stable = stable_prefix(self._previous, text)
        self._previous = text
        self.publish(SpeechPartial(self._revision, text, stable, samples / self.rate))

    def close(self) -> None:
        """No result from an abandoned or committed utterance can be published."""
        self._closed = True
        if self._task is not None and not self._task.done():
            self._task.cancel()
