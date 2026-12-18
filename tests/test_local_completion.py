import asyncio

from freefall.config import Config
from freefall.decide import get_decider
from freefall.decide.base import Answer, addressed_to_agent, risk, step_done
from freefall.decide.local import LocalDecider
from freefall.decide.local_completion import LocalCompletionDecider


def test_local_completion_routes_only_step_done(monkeypatch):
    class Verifier:
        async def decide(self, questions, **kwargs):
            assert [q.name for q in questions] == ["step_done"]
            assert kwargs["text"] == "delete the file"
            return [Answer("step_done", "predicate", probability=0.93)]

    monkeypatch.setenv("FREEFALL_REQUIRE_LOCAL_OLLAMA", "1")
    config = Config(provider="ollama:chosen-model", decider="local")
    decider = get_decider("local", config)
    assert isinstance(decider, LocalCompletionDecider)
    assert decider.verifier is None
    ordinary = asyncio.run(decider.decide([addressed_to_agent(), risk()], text="delete the file"))
    assert decider.verifier is None
    decider.verifier = Verifier()
    answers = asyncio.run(decider.decide([step_done(), addressed_to_agent(), risk()], text="delete the file"))
    assert answers[0].probability == 0.93
    assert answers[1].probability == ordinary[0].probability
    assert answers[2].score == ordinary[1].score
    assert answers[2].score == 4
    monkeypatch.delenv("FREEFALL_REQUIRE_LOCAL_OLLAMA")
    assert type(get_decider("local", config)) is LocalDecider
