"""An identical screen heartbeat is a fresh observation of the same pixels."""

import asyncio
import json
from unittest.mock import patch

import pytest
from PIL import Image

from freefall.capture import encode_jpeg
from freefall.config import Config
from freefall.privacy import FrameGuard
from freefall.server.session import HEADER, Session


@pytest.fixture
def session():
    s = Session(Config(log_sessions=False))
    try:
        yield s
    finally:
        s.tasks.close()


def packet(seq, jpeg):
    return HEADER.pack(1, seq / 4, seq) + jpeg


def test_heartbeat_reuses_only_the_jpeg(session):
    jpeg = encode_jpeg(Image.new("RGB", (160, 90), "blue"))
    with (
        patch.object(session.clock, "now", side_effect=[10.0, 11.0]),
        patch.object(Image, "open", wraps=Image.open) as decode,
    ):
        session.media(packet(1, jpeg))
        session.media(packet(2, jpeg))
    assert decode.call_count == 1

    meta = {"seq": 2, "display": 3, "changed_rect": []}
    asyncio.run(session.receive(json.dumps({"type": "media.frame.meta", "data": meta})))
    first, latest = session.ring.latest(2)
    assert (first.seq, first.t, first.changed) == (1, 10.0, True)
    assert (latest.seq, latest.t, latest.changed) == (2, 11.0, False)
    assert (latest.width, latest.height) == (160, 90)
    assert latest.jpeg is first.jpeg and latest.jpeg == jpeg
    assert first.meta == {"client_ts": 0.25, "display": 0}
    assert latest.meta == {"client_ts": 0.5, "display": 3, "changed_rect": [], "meta_received": True}
    assert (session.ring.changes, session.ring.last_changed_t) == (1, 10.0)


def test_only_consecutive_exact_matches_reuse_validation(session):
    jpeg = encode_jpeg(Image.new("RGB", (32, 32)))
    # A different JPEG comment can leave both the length and pixels unchanged.
    a = jpeg[:2] + b"\xff\xfe\x00\x03a" + jpeg[2:]
    b = jpeg[:2] + b"\xff\xfe\x00\x03b" + jpeg[2:]
    with patch.object(Image, "open", wraps=Image.open) as decode:
        for seq, data in enumerate((a, a, b, a), 1):
            session.media(packet(seq, data))
    assert decode.call_count == 3
    assert [f.changed for f in session.ring.latest(4)] == [True, False, True, True]
    with pytest.raises(OSError):
        session.media(packet(5, a[:-5]))
    assert session.ring.seq == 4


def test_heartbeat_still_checks_header_and_current_privacy_mask(session):
    jpeg = encode_jpeg(Image.new("RGB", (80, 60), "white"))
    session.media(packet(1, jpeg))
    with pytest.raises(ValueError, match="sequence"):
        session.media(packet(1, jpeg))
    with pytest.raises(ValueError, match="timestamp"):
        session.media(HEADER.pack(1, float("nan"), 2) + jpeg)

    session.frame_guard = FrameGuard([[0, 0, 10, 10]])
    session.media(packet(2, jpeg))
    assert session.frame_guard.tripped and session.frame_guard.blocked == 1
    assert session.ring.seq == 1


def test_dropped_jpeg_is_not_reused(session):
    jpeg = encode_jpeg(Image.new("RGB", (80, 60)))
    # The guard has not learned this window size yet.
    session.frame_guard = FrameGuard([])
    session.media(packet(1, jpeg))
    assert session.frame_guard.held == 1 and session.ring.newest() is None
    session.frame_guard = None
    with patch.object(Image, "open", wraps=Image.open) as decode:
        session.media(packet(2, jpeg))
    assert decode.call_count == 1
    assert session.ring.newest().changed



def reuse_packet(seq, previous):
    return HEADER.pack(4, seq / 4, seq) + previous.to_bytes(4, "big")


async def reuse_metadata(session, seq, **changes):
    data = {"seq": seq, "display": 1, "width": 80, "height": 60,
            "scale": 1.0, "captured": seq / 4 - 0.01}
    data.update(changes)
    await session.receive(json.dumps({"type": "media.frame.meta", "data": data}))


def test_negotiated_screen_reuse_is_fresh_only_after_metadata(session):
    async def run():
        jpeg = encode_jpeg(Image.new("RGB", (80, 60)))
        session.media(packet(1, jpeg))
        await reuse_metadata(session, 1)
        with pytest.raises(ValueError, match="reference"):
            session.media(reuse_packet(2, 1))
        session.frame_reuse = True
        session.media(reuse_packet(2, 1))
        assert session.ring.seq == 1 and session.frame_hold() is not None
        await reuse_metadata(session, 2)
        first, second = session.ring.latest(2)
        assert second.jpeg is first.jpeg and second.seq == 2
        assert second.t >= first.t and second.meta["captured"] > first.meta["captured"]
        assert not second.changed and session.ring.changes == 1
        assert session.frame_hold() is None
        with pytest.raises(ValueError, match="reference"):
            session.media(reuse_packet(3, 1))
        # Changed images still arrive as ordinary JPEGs.
        changed = encode_jpeg(Image.new("RGB", (80, 60), "blue"))
        session.media(packet(3, changed))
        await reuse_metadata(session, 3)
        assert session.ring.newest().changed and session.ring.changes == 2

    asyncio.run(run())


def test_screen_reuse_requires_full_recovery_after_hold(session):
    async def run():
        jpeg = encode_jpeg(Image.new("RGB", (80, 60)))
        session.frame_reuse = True
        session.media(packet(1, jpeg))
        await reuse_metadata(session, 1)
        session.note_frames_held("secure scan")
        with pytest.raises(ValueError, match="reference"):
            session.media(reuse_packet(2, 1))
        session.note_frames_held(None)
        with pytest.raises(ValueError, match="reference"):
            session.media(reuse_packet(2, 1))
        session.media(packet(2, jpeg))
        await reuse_metadata(session, 2)
        session.media(reuse_packet(3, 2))
        with pytest.raises(ValueError, match="capture time"):
            await reuse_metadata(session, 3, captured=0.1)
        assert session.ring.seq == 2 and session.frame_hold() is not None

    asyncio.run(run())



@pytest.mark.parametrize("bad_metadata", [
    {"seq": 3}, {"width": 81}, {"display": 2}, {"scale": 2.0},
    {"region": [0, 0, 80, 60]}, {"captured": 0.24}, {"captured": 1.0},
])
def test_reference_requires_matching_fresh_metadata_before_resync(session, bad_metadata):
    async def run():
        from freefall.capture.ring import shows_after
        jpeg = encode_jpeg(Image.new("RGB", (80, 60)))
        session.frame_reuse = True
        session.media(packet(1, jpeg))
        await reuse_metadata(session, 1)
        session.media(reuse_packet(2, 1))
        assert not shows_after(session.ring.newest(), -1.0, 0.3)
        assert session.frame_hold() is not None
        data = {"seq": 2, "display": 1, "width": 80, "height": 60,
                "scale": 1.0, "captured": 0.49} | bad_metadata
        with pytest.raises(ValueError, match="frame reuse"):
            await session.receive(json.dumps({"type": "media.frame.meta", "data": data}))
        assert session.ring.seq == 1 and session.frame_hold() is not None
        session.media(packet(3, jpeg))
        await reuse_metadata(session, 3)
        assert session.ring.seq == 3 and session.frame_hold() is None
        assert shows_after(session.ring.newest(), -1.0, 0.3)

    asyncio.run(run())


def test_reference_interleaved_with_hold_cannot_be_revived_by_late_metadata(session):
    async def run():
        jpeg = encode_jpeg(Image.new("RGB", (80, 60)))
        session.frame_reuse = True
        session.media(packet(1, jpeg))
        await reuse_metadata(session, 1)
        session.media(reuse_packet(2, 1))
        session.note_frames_held("secure scan")
        session.note_frames_held(None)
        await reuse_metadata(session, 2)
        assert session.ring.seq == 1
        assert session.frame_hold() is not None
        session.media(packet(3, jpeg))
        await reuse_metadata(session, 3)
        session.media(reuse_packet(4, 3))
        await reuse_metadata(session, 4)
        assert session.ring.seq == 4 and session.frame_hold() is None

    asyncio.run(run())
