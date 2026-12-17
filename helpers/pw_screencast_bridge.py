#!/usr/bin/python3
"""PipeWire ScreenCast -> GStreamer BGRA8 frame bridge for LexiGame.

Runs under ``/usr/bin/python3`` using PyGObject (``gi`` + ``Gst 1.0``) so the
Rust core (``lexigame-os``) can consume Wayland ScreenCast frames without
needing ``libclang`` / ``pipewire-devel`` at compile time (ADR-001).

Binary Stream Protocol (default ``--output -`` or named FIFO path):
    Each emitted frame is packed tightly in little-endian byte order:
        ``struct.pack("<IIQ", width, height, timestamp_ms)`` (16 bytes)
        followed immediately by ``width * height * 4`` bytes of ``BGRA8``
        pixels (row stride strictly equal to ``width * 4``).

Shared-Memory Ring Protocol (optional ``--shm-ring <path>``):
    File header (32 bytes, ``<8sIIIIQ``):
        magic (``b"LXGMSHM1"``), version (``1``), slot_count, slot_stride,
        latest_slot, write_seq
    Slot i (offset ``32 + i * slot_stride``), slot header (32 bytes, ``<QQIIII``):
        seq, timestamp_ms, width, height, byte_len, reserved (0),
        followed by ``byte_len`` bytes of tightly packed ``BGRA8`` pixels.
"""

from __future__ import annotations

import argparse
import json
import mmap
import os
import signal
import struct
import sys
import tempfile
import threading
import time
from typing import BinaryIO, Optional, Tuple

import gi

gi.require_version("Gst", "1.0")
gi.require_version("GstVideo", "1.0")
from gi.repository import Gst, GstVideo  # noqa: E402

FRAME_HEADER_STRUCT = struct.Struct("<IIQ")
SHM_MAGIC = b"LXGMSHM1"
SHM_VERSION = 1
SHM_FILE_HEADER_STRUCT = struct.Struct("<8sIIIIQ")
SHM_SLOT_HEADER_STRUCT = struct.Struct("<QQIIII")


def parse_crop(raw: Optional[str]) -> Optional[Tuple[int, int, int, int]]:
    """Parse ``x,y,w,h`` crop specification into integer tuple."""
    if raw is None:
        return None
    parts = [p.strip() for p in raw.split(",")]
    if len(parts) != 4:
        raise ValueError(f"Expected crop 'x,y,w,h', got {raw!r}")
    x, y, w, h = (int(p) for p in parts)
    if w <= 0 or h <= 0:
        raise ValueError(f"Crop width and height must be positive, got {w}x{h}")
    if x < 0 or y < 0:
        raise ValueError(f"Crop origin must be non-negative, got ({x},{y})")
    return (x, y, w, h)


def parse_size(raw: str) -> Tuple[int, int]:
    """Parse ``WxH`` test resolution."""
    parts = raw.lower().split("x")
    if len(parts) != 2:
        raise ValueError(f"Expected size 'WxH', got {raw!r}")
    w, h = int(parts[0]), int(parts[1])
    if w <= 0 or h <= 0:
        raise ValueError(f"Size must be positive, got {w}x{h}")
    return w, h


def extract_bgra_frame(
    sample: Gst.Sample,
    crop: Optional[Tuple[int, int, int, int]],
) -> Optional[Tuple[int, int, int, bytes]]:
    """Extract tightly packed BGRA8 pixels and metadata from a GstSample.

    Returns ``(width, height, timestamp_ms, bgra_bytes)`` or ``None`` if crop
    falls completely outside frame bounds.
    """
    buf = sample.get_buffer()
    caps = sample.get_caps()
    if buf is None or caps is None:
        return None

    info = GstVideo.VideoInfo.new_from_caps(caps)
    src_w = int(info.width)
    src_h = int(info.height)
    stride = int(info.stride[0]) if info.stride else src_w * 4
    offset = int(info.offset[0]) if info.offset else 0

    vmeta = GstVideo.buffer_get_video_meta(buf)
    if vmeta is not None:
        src_w = int(vmeta.width)
        src_h = int(vmeta.height)
        if vmeta.n_planes > 0:
            stride = int(vmeta.stride[0])
            offset = int(vmeta.offset[0])

    if src_w <= 0 or src_h <= 0:
        return None

    pts = buf.pts
    if pts != Gst.CLOCK_TIME_NONE:
        timestamp_ms = int(pts // 1_000_000)
    else:
        timestamp_ms = int(time.monotonic_ns() // 1_000_000)

    if crop is not None:
        cx, cy, cw, ch = crop
        x0 = max(0, min(cx, src_w))
        y0 = max(0, min(cy, src_h))
        x1 = max(x0, min(cx + cw, src_w))
        y1 = max(y0, min(cy + ch, src_h))
        out_w = x1 - x0
        out_h = y1 - y0
        if out_w <= 0 or out_h <= 0:
            return None
    else:
        x0, y0, out_w, out_h = 0, 0, src_w, src_h

    ok, map_info = buf.map(Gst.MapFlags.READ)
    if not ok:
        raise RuntimeError("Failed to map GstBuffer for reading")

    try:
        mv = memoryview(map_info.data)
        row_bytes = out_w * 4
        if x0 == 0 and y0 == 0 and out_w == src_w and stride == row_bytes and offset == 0:
            payload = bytes(mv[: out_h * row_bytes])
        else:
            out = bytearray(out_w * out_h * 4)
            out_mv = memoryview(out)
            x_byte_off = x0 * 4
            for row in range(out_h):
                src_start = offset + (y0 + row) * stride + x_byte_off
                dst_start = row * row_bytes
                out_mv[dst_start : dst_start + row_bytes] = mv[
                    src_start : src_start + row_bytes
                ]
            payload = bytes(out)
    finally:
        buf.unmap(map_info)

    return out_w, out_h, timestamp_ms, payload


class ShmRingWriter:
    """Writes tightly packed BGRA8 frames into a fixed-slot mmap ring file."""

    def __init__(self, path: str, slot_count: int = 2) -> None:
        if slot_count < 2:
            raise ValueError("slot_count must be >= 2")
        self.path = path
        self.slot_count = slot_count
        self._fd: Optional[int] = None
        self._mm: Optional[mmap.mmap] = None
        self._slot_stride = 0
        self._seq = 0

    def _ensure_mapped(self, payload_len: int) -> None:
        needed_stride = SHM_SLOT_HEADER_STRUCT.size + payload_len
        if self._mm is not None and needed_stride <= self._slot_stride:
            return
        if self._mm is not None:
            self._mm.close()
            self._mm = None
        if self._fd is not None:
            os.close(self._fd)
            self._fd = None

        # Round slot stride up to 4 KiB page boundary for clean alignment.
        self._slot_stride = ((needed_stride + 4095) // 4096) * 4096
        total_size = SHM_FILE_HEADER_STRUCT.size + self.slot_count * self._slot_stride
        parent = os.path.dirname(os.path.abspath(self.path))
        if parent:
            os.makedirs(parent, exist_ok=True)
        self._fd = os.open(self.path, os.O_RDWR | os.O_CREAT | os.O_TRUNC, 0o600)
        os.ftruncate(self._fd, total_size)
        self._mm = mmap.mmap(self._fd, total_size, mmap.MAP_SHARED, mmap.PROT_WRITE | mmap.PROT_READ)
        self._mm[: SHM_FILE_HEADER_STRUCT.size] = SHM_FILE_HEADER_STRUCT.pack(
            SHM_MAGIC,
            SHM_VERSION,
            self.slot_count,
            self._slot_stride,
            0,
            self._seq,
        )

    def write_frame(self, width: int, height: int, timestamp_ms: int, payload: bytes) -> int:
        self._ensure_mapped(len(payload))
        assert self._mm is not None
        self._seq += 1
        slot_idx = (self._seq - 1) % self.slot_count
        slot_offset = SHM_FILE_HEADER_STRUCT.size + slot_idx * self._slot_stride
        hdr_end = slot_offset + SHM_SLOT_HEADER_STRUCT.size
        self._mm[slot_offset:hdr_end] = SHM_SLOT_HEADER_STRUCT.pack(
            self._seq,
            timestamp_ms,
            width,
            height,
            len(payload),
            0,
        )
        self._mm[hdr_end : hdr_end + len(payload)] = payload
        # Publish latest_slot and monotonic write_seq after slot data is written.
        self._mm[: SHM_FILE_HEADER_STRUCT.size] = SHM_FILE_HEADER_STRUCT.pack(
            SHM_MAGIC,
            SHM_VERSION,
            self.slot_count,
            self._slot_stride,
            slot_idx,
            self._seq,
        )
        return self._seq

    def close(self) -> None:
        if self._mm is not None:
            self._mm.close()
            self._mm = None
        if self._fd is not None:
            os.close(self._fd)
            self._fd = None


def build_pipeline_string(
    source: str,
    fd: Optional[int],
    node_id: Optional[str],
    test_size: Tuple[int, int],
    test_num_buffers: int,
    test_pattern: str = "smpte",
    drop_buffers: Optional[bool] = None,
) -> str:
    """Construct GStreamer launch string outputting system-memory BGRA to appsink."""
    if source == "pipewire":
        if fd is None or not node_id:
            raise ValueError("--fd and --node-id are required when --source=pipewire")
        src_part = (
            f"pipewiresrc fd={fd} path={node_id} do-timestamp=true "
            f"keepalive-time=1000 ! video/x-raw"
        )
        drop = True if drop_buffers is None else drop_buffers
    elif source == "videotestsrc":
        tw, th = test_size
        nb_part = f" num-buffers={test_num_buffers}" if test_num_buffers > 0 else ""
        src_part = (
            f"videotestsrc{nb_part} pattern={test_pattern} is-live=false ! "
            f"video/x-raw,width={tw},height={th},framerate=30/1"
        )
        drop = False if drop_buffers is None else drop_buffers
    else:
        raise ValueError(f"Unsupported source: {source!r}")

    if drop:
        sink_opts = "max-buffers=1 drop=true"
    else:
        sink_opts = "max-buffers=8 drop=false"

    return (
        f"{src_part} ! videoconvert ! video/x-raw,format=BGRA ! "
        f"appsink name=sink emit-signals=false {sink_opts} sync=false"
    )


def run_bridge(
    source: str,
    fd: Optional[int],
    node_id: Optional[str],
    crop: Optional[Tuple[int, int, int, int]],
    max_fps: float,
    max_frames: int,
    stream: Optional[BinaryIO],
    shm_writer: Optional[ShmRingWriter],
    test_size: Tuple[int, int] = (320, 180),
    test_num_buffers: int = 0,
    test_pattern: str = "smpte",
    install_signals: bool = True,
) -> int:
    """Run GStreamer capture pipeline and forward BGRA8 frames until EOS/stop."""
    Gst.init(None)

    launch = build_pipeline_string(
        source=source,
        fd=fd,
        node_id=node_id,
        test_size=test_size,
        test_num_buffers=test_num_buffers,
        test_pattern=test_pattern,
    )
    pipeline = Gst.parse_launch(launch)
    sink = pipeline.get_by_name("sink")
    bus = pipeline.get_bus()
    if sink is None or bus is None:
        raise RuntimeError("Failed to locate appsink or bus in GStreamer pipeline")

    stop_event = threading.Event()
    prev_sigint = None
    prev_sigterm = None

    def _handle_signal(_signum: int, _frame: object) -> None:
        stop_event.set()

    if install_signals:
        prev_sigint = signal.getsignal(signal.SIGINT)
        prev_sigterm = signal.getsignal(signal.SIGTERM)
        signal.signal(signal.SIGINT, _handle_signal)
        signal.signal(signal.SIGTERM, _handle_signal)

    min_interval_s = (1.0 / max_fps) if max_fps > 0.0 else 0.0
    last_emit_s = 0.0
    emitted = 0
    exit_code = 0

    ret = pipeline.set_state(Gst.State.PLAYING)
    if ret == Gst.StateChangeReturn.FAILURE:
        pipeline.set_state(Gst.State.NULL)
        raise RuntimeError("Unable to set GStreamer pipeline to PLAYING")

    try:
        while not stop_event.is_set():
            sample = sink.emit("try-pull-sample", 100 * Gst.MSECOND)
            if sample is None:
                while True:
                    msg = bus.pop_filtered(
                        Gst.MessageType.ERROR | Gst.MessageType.EOS | Gst.MessageType.WARNING
                    )
                    if msg is None:
                        break
                    if msg.type == Gst.MessageType.ERROR:
                        err, dbg = msg.parse_error()
                        print(
                            f"pw_screencast_bridge error: {err.message} ({dbg})",
                            file=sys.stderr,
                        )
                        exit_code = 1
                        stop_event.set()
                        break
                    if msg.type == Gst.MessageType.WARNING:
                        warn, _ = msg.parse_warning()
                        print(
                            f"pw_screencast_bridge warning: {warn.message}",
                            file=sys.stderr,
                        )
                    if msg.type == Gst.MessageType.EOS:
                        stop_event.set()
                        break
                if sink.get_property("eos"):
                    break
                continue

            # Drain non-fatal/fatal bus events promptly without starving pulled samples.
            while True:
                msg = bus.pop_filtered(
                    Gst.MessageType.ERROR | Gst.MessageType.WARNING
                )
                if msg is None:
                    break
                if msg.type == Gst.MessageType.ERROR:
                    err, dbg = msg.parse_error()
                    print(
                        f"pw_screencast_bridge error: {err.message} ({dbg})",
                        file=sys.stderr,
                    )
                    exit_code = 1
                    stop_event.set()
                    break
                if msg.type == Gst.MessageType.WARNING:
                    warn, _ = msg.parse_warning()
                    print(
                        f"pw_screencast_bridge warning: {warn.message}",
                        file=sys.stderr,
                    )
            if stop_event.is_set():
                break

            now_s = time.monotonic()
            if min_interval_s > 0.0 and last_emit_s > 0.0 and (now_s - last_emit_s) < min_interval_s:
                continue

            extracted = extract_bgra_frame(sample, crop)
            if extracted is None:
                continue

            width, height, timestamp_ms, payload = extracted
            last_emit_s = now_s

            if shm_writer is not None:
                shm_writer.write_frame(width, height, timestamp_ms, payload)

            if stream is not None:
                try:
                    stream.write(FRAME_HEADER_STRUCT.pack(width, height, timestamp_ms))
                    stream.write(payload)
                    stream.flush()
                except BrokenPipeError:
                    # Downstream consumer exited cleanly.
                    break

            emitted += 1
            if max_frames > 0 and emitted >= max_frames:
                break
    finally:
        pipeline.set_state(Gst.State.NULL)
        if install_signals:
            if prev_sigint is not None:
                signal.signal(signal.SIGINT, prev_sigint)
            if prev_sigterm is not None:
                signal.signal(signal.SIGTERM, prev_sigterm)

    return exit_code


def _read_stream_frames(data: bytes) -> list[Tuple[int, int, int, bytes]]:
    frames = []
    pos = 0
    while pos < len(data):
        if pos + FRAME_HEADER_STRUCT.size > len(data):
            raise AssertionError("Truncated frame header in self-test stream")
        width, height, ts_ms = FRAME_HEADER_STRUCT.unpack_from(data, pos)
        pos += FRAME_HEADER_STRUCT.size
        expected_len = width * height * 4
        if pos + expected_len > len(data):
            raise AssertionError("Truncated BGRA payload in self-test stream")
        payload = data[pos : pos + expected_len]
        pos += expected_len
        frames.append((width, height, ts_ms, payload))
    return frames


def run_self_test() -> int:
    """Verify Gst BGRA serialization, cropping, EOS, and SHM ring via videotestsrc."""
    with tempfile.TemporaryDirectory(prefix="lexigame_pw_test_") as tmpdir:
        # 1. Full-frame stream test (320x180, 5 frames)
        stream_path = os.path.join(tmpdir, "frames_full.bin")
        with open(stream_path, "wb") as f:
            rc = run_bridge(
                source="videotestsrc",
                fd=None,
                node_id=None,
                crop=None,
                max_fps=0.0,
                max_frames=0,
                stream=f,
                shm_writer=None,
                test_size=(320, 180),
                test_num_buffers=5,
                install_signals=False,
            )
            assert rc == 0, f"Full stream pipeline exited with {rc}"

        with open(stream_path, "rb") as f:
            full_frames = _read_stream_frames(f.read())
        assert len(full_frames) == 5, f"Expected 5 frames, got {len(full_frames)}"
        for idx, (w, h, ts, payload) in enumerate(full_frames):
            assert (w, h) == (320, 180), f"Unexpected dims {(w, h)}"
            assert len(payload) == 320 * 180 * 4
            row0_pixels = {payload[i : i + 4] for i in range(0, w * 4, 4)}
            assert len(row0_pixels) >= 6, f"Expected SMPTE color bars, got {len(row0_pixels)} colors"
            # BGRA8 alpha channel in opaque SMPTE frames should be 255
            assert payload[3] == 255
            if idx > 0:
                assert ts >= full_frames[idx - 1][2], "Timestamps must be non-decreasing"

        # 2. Odd-width + ROI crop + SHM ring test (321x180 -> crop 40,30,120,60)
        crop_path = os.path.join(tmpdir, "frames_crop.bin")
        shm_path = os.path.join(tmpdir, "ring.shm")
        shm = ShmRingWriter(shm_path, slot_count=2)
        try:
            with open(crop_path, "wb") as f:
                rc = run_bridge(
                    source="videotestsrc",
                    fd=None,
                    node_id=None,
                    crop=(40, 30, 120, 60),
                    max_fps=0.0,
                    max_frames=3,
                    stream=f,
                    shm_writer=shm,
                    test_size=(321, 180),
                    test_num_buffers=5,
                    install_signals=False,
                )
                assert rc == 0, f"Crop/SHM pipeline exited with {rc}"
        finally:
            shm.close()

        with open(crop_path, "rb") as f:
            crop_frames = _read_stream_frames(f.read())
        assert len(crop_frames) == 3, f"Expected 3 cropped frames, got {len(crop_frames)}"
        for w, h, _ts, payload in crop_frames:
            assert (w, h) == (120, 60)
            assert len(payload) == 120 * 60 * 4

        # Verify SHM ring header and latest slot bytes match final cropped frame.
        with open(shm_path, "rb") as f:
            shm_raw = f.read()
        magic, ver, slot_count, slot_stride, latest_slot, write_seq = (
            SHM_FILE_HEADER_STRUCT.unpack_from(shm_raw, 0)
        )
        assert magic == SHM_MAGIC
        assert ver == SHM_VERSION
        assert slot_count == 2
        assert write_seq == 3
        assert latest_slot == (3 - 1) % 2
        slot_off = SHM_FILE_HEADER_STRUCT.size + latest_slot * slot_stride
        s_seq, _s_ts, sw, sh, byte_len, reserved = SHM_SLOT_HEADER_STRUCT.unpack_from(
            shm_raw, slot_off
        )
        assert (s_seq, sw, sh, byte_len, reserved) == (3, 120, 60, 120 * 60 * 4, 0)
        shm_payload = shm_raw[
            slot_off + SHM_SLOT_HEADER_STRUCT.size : slot_off + SHM_SLOT_HEADER_STRUCT.size + byte_len
        ]
        assert shm_payload == crop_frames[-1][3]

    report = {
        "status": "ok",
        "gst_version": ".".join(str(v) for v in Gst.version()),
        "pipewiresrc_available": Gst.ElementFactory.find("pipewiresrc") is not None,
        "videotestsrc_frames": len(full_frames),
        "full_frame_dims": [320, 180],
        "crop_frame_dims": [120, 60],
        "shm_write_seq": 3,
    }
    print(json.dumps(report, indent=2))
    return 0


def parse_args(argv: list[str]) -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        description="PipeWire ScreenCast GStreamer BGRA8 bridge for LexiGame"
    )
    parser.add_argument("--fd", type=int, default=None, help="PipeWire remote file descriptor")
    parser.add_argument(
        "--node-id",
        "--path",
        dest="node_id",
        type=str,
        default=None,
        help="PipeWire node ID (pipewiresrc path property)",
    )
    parser.add_argument(
        "--crop",
        type=str,
        default=None,
        help="Optional ROI crop in source pixels: x,y,w,h",
    )
    parser.add_argument(
        "--max-fps",
        type=float,
        default=10.0,
        help="Maximum output frame rate in Hz (default: 10.0, <=0 disables throttling)",
    )
    parser.add_argument(
        "--max-frames",
        type=int,
        default=0,
        help="Stop after emitting N frames (0 = unlimited)",
    )
    parser.add_argument(
        "--output",
        type=str,
        default="-",
        help="Output stream path ('-' for stdout, FIFO/file path, or 'none' with --shm-ring)",
    )
    parser.add_argument(
        "--shm-ring",
        type=str,
        default=None,
        help="Optional POSIX mmap ring buffer file path for zero-copy latest-frame reads",
    )
    parser.add_argument(
        "--shm-slots",
        type=int,
        default=2,
        help="Number of slots in --shm-ring (default: 2)",
    )
    parser.add_argument(
        "--source",
        choices=("pipewire", "videotestsrc"),
        default="pipewire",
        help="Video source backend (default: pipewire)",
    )
    parser.add_argument(
        "--test-size",
        type=str,
        default="320x180",
        help="Frame dimensions WxH when --source=videotestsrc (default: 320x180)",
    )
    parser.add_argument(
        "--self-test",
        action="store_true",
        help="Run offline GStreamer videotestsrc self-test and exit",
    )
    return parser.parse_args(argv)


def main(argv: list[str] | None = None) -> int:
    args = parse_args(sys.argv[1:] if argv is None else argv)
    if args.self_test:
        return run_self_test()

    try:
        crop = parse_crop(args.crop)
        test_size = parse_size(args.test_size)
        if args.source == "pipewire" and (args.fd is None or not args.node_id):
            raise ValueError("--fd and --node-id are required when --source=pipewire")
    except ValueError as exc:
        print(f"pw_screencast_bridge error: {exc}", file=sys.stderr)
        return 2

    shm_writer = ShmRingWriter(args.shm_ring, slot_count=args.shm_slots) if args.shm_ring else None
    stream: Optional[BinaryIO] = None
    opened_stream = False

    if args.output == "none" or (args.shm_ring and args.output == "-"):
        stream = None
    elif args.output == "-":
        stream = sys.stdout.buffer
    else:
        stream = open(args.output, "wb")
        opened_stream = True

    try:
        return run_bridge(
            source=args.source,
            fd=args.fd,
            node_id=args.node_id,
            crop=crop,
            max_fps=args.max_fps,
            max_frames=args.max_frames,
            stream=stream,
            shm_writer=shm_writer,
            test_size=test_size,
            test_num_buffers=0,
        )
    finally:
        if opened_stream and stream is not None:
            stream.close()
        if shm_writer is not None:
            shm_writer.close()


if __name__ == "__main__":
    raise SystemExit(main())
