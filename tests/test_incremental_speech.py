import asyncio

from freefall.audio.incremental import IncrementalTranscriber, stable_prefix


def test_stable_prefix_requires_matching_words_and_drops_revised_tail():
    assert stable_prefix("Open Notepad", "Open Notepad, then type hello") == "Open Notepad,"
    assert stable_prefix("Open Notepad", "Open Calculator") == "Open"
    assert stable_prefix("Open Notepad", "Do not open Notepad") == ""


def test_incremental_coalesces_one_inference_and_invalidates_late_result():
    async def run():
        released = asyncio.Event()
        events = []

        class STT:
            calls = 0

            async def transcribe(self, pcm, rate):
                self.calls += 1
                try:
                    await released.wait()
                except asyncio.CancelledError:
                    # A native recognizer may finish even after cancellation.
                    return "late stale hypothesis"
                return "open Notepad" if self.calls == 1 else "open Notepad and type hello"

        stt = STT()
        partial = IncrementalTranscriber(stt, 1000, events.append, minimum_s=.5, interval_s=.5)
        assert not partial.offer(400, lambda: bytes(800))
        assert partial.offer(500, lambda: bytes(1000))
        assert not partial.offer(1000, lambda: bytes(2000))
        await asyncio.sleep(0)
        released.set()
        await asyncio.sleep(0)
        assert events[0].stable == ""
        assert partial.offer(1000, lambda: bytes(2000))
        await asyncio.sleep(0)
        assert events[1].stable == "open Notepad"
        released.clear()
        assert partial.offer(1500, lambda: bytes(3000))
        await asyncio.sleep(0)
        partial.close()
        await asyncio.sleep(0)
        assert len(events) == 2
        assert not partial.offer(2000, lambda: bytes(4000))

    asyncio.run(run())
