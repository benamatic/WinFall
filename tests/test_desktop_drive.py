import asyncio
import json
from io import BytesIO
from unittest.mock import AsyncMock

import pytest
from PIL import Image

from freefall.config import Config
from freefall.server.session import HEADER, Session
from freefall.brain.prompt import system_prompt


DISPLAY = {"id": 1, "width_pt": 2560, "height_pt": 1080, "scale": 1, "origin": [-1280, 0]}


def create_data(**changes):
    data = dict(mode="drive", modes=["dry-run", "drive"], platform="windows", capture="screen",
                drive_consent=True, desktop_drive_consent=True, displays=[DISPLAY])
    data.update(changes)
    return data


def session(owner=True):
    s = Session(Config(provider="fake", decider="fake", drive_allowed=True), ws=object())
    s.owner = owner
    s.emit = AsyncMock()
    return s


@pytest.mark.parametrize("owner, changes", [
    (False, {}),
    (True, {"desktop_drive_consent": False}),
    (True, {"drive_consent": False}),
    (True, {"target_app": "Notepad"}),
    (True, {"capture": "app"}),
    (True, {"platform": "macos"}),
    (True, {"displays": [DISPLAY, dict(DISPLAY, id=2)]}),
    (True, {"displays": [dict(DISPLAY, id=2)]}),
])
def test_desktop_drive_requires_full_screen_owner_consent(owner, changes):
    async def run():
        s = session(owner)
        try:
            with pytest.raises(ValueError, match="consent"):
                await s.create(create_data(**changes))
        finally:
            s.tasks.close()
    asyncio.run(run())


def jpeg(seq, size=(256, 108)):
    buf = BytesIO()
    Image.new("RGB", size, "white").save(buf, "JPEG")
    return HEADER.pack(1, 0.5, seq) + buf.getvalue()


async def metadata(s, seq, **changes):
    data = dict(seq=seq, display=1, width=256, height=108, scale=0.1, captured=0.4)
    data.update(changes)
    await s.receive(json.dumps({"type": "media.frame.meta", "data": data}))


async def client_state(s, **changes):
    await s.receive(json.dumps({"type": "client.state", "data": dict(held=[], **changes)}))


def test_desktop_frames_wait_for_verified_scope_and_never_fall_back_on_hold():
    async def run():
        s = session()
        try:
            await s.create(create_data())
            assert s.consent and s.desktop_drive_session
            s.media(jpeg(1))
            assert s.ring.newest() is None and s.frame_hold() is not None
            await metadata(s, 1)
            assert s.ring.newest().seq == 1 and s.frame_hold() is None
            # A private crop or another display must never enter the model ring.
            for seq, changes in ((2, {"region": [0, 0, 256, 108]}), (3, {"display": 2}), (4, {"width": 255})):
                s.media(jpeg(seq))
                with pytest.raises(ValueError, match="aggregate"):
                    await metadata(s, seq, **changes)
                assert s.ring.newest().seq == 1 and s.frame_hold() is not None
            s.media(jpeg(5))
            await metadata(s, 5)
            assert s.ring.newest().seq == 5 and s.frame_hold() is None
            assert [f.seq for f in s.ring.latest(8)] == [1, 5]
            # A valid scope still cannot make a frame taken during a privacy
            # hold actionable after the client clears that hold.
            await client_state(s, frames_held="capture held")
            s.media(jpeg(6))
            await metadata(s, 6)
            assert s.frame_hold() is not None
            await client_state(s, frames_held=None)
            assert s.frame_hold() is not None
            s.media(jpeg(7))
            await metadata(s, 7)
            assert s.frame_hold() is None
            await client_state(s, drive_consent=False)
            assert s.mode == "dry-run" and not s.consent
            await client_state(s, drive_consent=True, desktop_drive_consent=True)
            with pytest.raises(ValueError, match="consent"):
                s.validate_mode("drive")
        finally:
            s.tasks.close()
    asyncio.run(run())


def test_windows_private_drive_still_uses_owner_and_private_capture():
    async def run():
        s = session()
        try:
            await s.create(create_data(desktop_drive_consent=False, target_app="Fixture", capture="app"))
            assert s.consent and not s.desktop_drive_session
        finally:
            s.tasks.close()
    asyncio.run(run())


def test_windows_scroll_prompt_uses_whole_detents_only_on_windows():
    assert "multiples of 120" in system_prompt(platform="windows")
    assert "multiples of 120" not in system_prompt(platform="macos")
    assert "multiples of 120" not in system_prompt(platform="linux")



def test_desktop_reuses_pixels_only_with_verified_fresh_aggregate_scope():
    async def run():
        s = session()
        try:
            await s.create(create_data(capabilities=["frame.reuse"]))
            assert s.frame_reuse
            assert any(args[0] == "session.created" and kwargs.get("frame_reuse") is True
                       for args, kwargs in s.emit.await_args_list)
            s.media(jpeg(1))
            await metadata(s, 1)
            s.media(HEADER.pack(4, 0.7, 2) + (1).to_bytes(4, "big"))
            assert s.ring.seq == 1 and s.frame_hold() is not None
            with pytest.raises(ValueError, match="frame reuse"):
                await metadata(s, 2, captured=0.6, region=[0, 0, 256, 108])
            assert s.ring.seq == 1 and s.frame_hold() is not None
            s.media(jpeg(3))
            await metadata(s, 3)
            s.media(HEADER.pack(4, 0.7, 4) + (3).to_bytes(4, "big"))
            await metadata(s, 4, captured=0.6)
            assert s.ring.seq == 4 and not s.ring.newest().changed
            assert s.frame_hold() is None
            await client_state(s, drive_consent=False)
            assert not s.consent and s.mode == "dry-run"
            with pytest.raises(ValueError, match="consent"):
                s.validate_mode("drive")
        finally:
            s.tasks.close()
    asyncio.run(run())
