from __future__ import annotations

from ..config import Config
from ..providers import get_provider
from .local import LocalDecider
from .structured import StructuredDecider


class LocalCompletionDecider(LocalDecider):
    """Use the selected local planner to verify a completed visual task."""

    def __init__(self, config: Config):
        self.config = config
        self.verifier: StructuredDecider | None = None

    async def decide(self, questions, *, text="", images=(), state=None):
        completion = [q for q in questions if q.name == "step_done" and q.kind == "predicate"]
        if not completion:
            return await super().decide(questions, text=text, images=images, state=state)
        answers = await super().decide(questions, text=text, images=images, state=state)
        if self.verifier is None:
            self.verifier = StructuredDecider(get_provider(self.config.provider, self.config))
        verified = await self.verifier.decide(completion, text=text, images=images, state=state)
        by_name = {answer.name: answer for answer in verified}
        return [by_name.get(answer.name, answer) for answer in answers]
