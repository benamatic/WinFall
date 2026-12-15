"""Scripted provider for tests and offline demos: streams canned text in
small chunks with optional delays, like a real model."""
from __future__ import annotations

import asyncio
from typing import AsyncIterator, Sequence

from .base import Frame, Message, StreamTiming, ToolSpec

DEFAULT_SCRIPT = 'press cmd+space\ntype "Safari"\npress return\nwait 500\ndone "opened Safari (scripted)"\n'


class FakeProvider:
    supports_images = True
    supports_audio_in = False

    def __init__(self, model: str = "", script: str | list[str] | None = None, chunk: int = 7, delay_s: float = 0.0):
        self.model = model or "scripted"
        self.name = f"fake:{self.model}"
        self.scripts = [script] if isinstance(script, str) else list(script or [DEFAULT_SCRIPT])
        self.chunk = chunk
        self.delay_s = delay_s
        self.calls: list[dict] = []
        self.timing = StreamTiming()

    async def stream(
        self,
        messages: list[Message],
        *,
        images: Sequence[Frame] = (),
        tools: Sequence[ToolSpec] = (),
        max_tokens: int = 800,
    ) -> AsyncIterator[str]:
        self.timing = StreamTiming()
        self.calls.append({"messages": messages, "images": len(images)})
        idx = min(len(self.calls) - 1, len(self.scripts) - 1)
        text = self.scripts[idx]
        self.timing.mark_headers()
        for i in range(0, len(text), self.chunk):
            if self.delay_s:
                await asyncio.sleep(self.delay_s)
            self.timing.mark_token()
            yield text[i : i + self.chunk]
        self.timing.mark_done()


def create(model: str, config) -> FakeProvider:
    return FakeProvider(model)
