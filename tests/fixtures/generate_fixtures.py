#!/usr/bin/env python3
"""Synthetic game-frame benchmark & test fixture generator for LexiGame.

Generates reproducible game screenshot PNGs and aligned ground-truth JSON
manifests under ``tests/fixtures/`` using OpenCV, NumPy, Pillow, and verified
system fonts (falling back gracefully across Linux distributions).

Generated fixtures:
  1. ``dark_rpg_subtitle.png`` / ``.json``
     Semi-transparent dark dialogue box over textured torchlit stone backdrop;
     multi-line serif RPG dialogue with contractions and punctuation.
  2. ``pixel_retro_dialogue.png`` / ``.json``
     Crisp 5x7 bitmap pixel-art dialogue rendered at 320x180 and integer
     nearest-neighbor upscaled 2x to 640x360 (14px glyph height).
  3. ``neon_hud_tooltip.png`` / ``.json``
     Bright cyan/amber sci-fi/action-RPG tooltip with gaming stats and
     "Parry grants +25% Poise Damage on cooldown".
  4. ``typewriter_seq_01.png`` .. ``_03.png`` / ``.json`` (+ ``typewriter_seq.json``)
     3 progressive typewriter reveal frames with animated background shimmer/
     particle jitter behind a translucent subtitle box, plus Sobel/dHash metrics.
  5. ``drm_black_frame.png`` / ``.json``
     Near-black HDCP/DRM protected frame (mean luma < 2.0, stddev < 1.0).
"""

from __future__ import annotations

import argparse
import json
import os
import re
import shutil
import subprocess
from dataclasses import dataclass
from pathlib import Path
from typing import Any, Dict, List, Optional, Sequence, Tuple

import cv2
import numpy as np
from PIL import Image, ImageDraw, ImageFont

FIXTURES_DIR = Path(__file__).resolve().parent

SERIF_FONT_CANDIDATES = [
    "/usr/share/fonts/google-noto/NotoSerif-SemiBold.ttf",
    "/usr/share/fonts/google-noto/NotoSerif-Regular.ttf",
    "/usr/share/fonts/google-crosextra-caladea-fonts/Caladea-Bold.ttf",
    "/usr/share/fonts/liberation-serif-fonts/LiberationSerif-Bold.ttf",
    "/usr/share/fonts/truetype/noto/NotoSerif-Regular.ttf",
    "/usr/share/fonts/truetype/liberation/LiberationSerif-Bold.ttf",
    "/usr/share/fonts/truetype/dejavu/DejaVuSerif-Bold.ttf",
]

SANS_FONT_CANDIDATES = [
    "/usr/share/fonts/open-sans/OpenSans-Semibold.ttf",
    "/usr/share/fonts/open-sans/OpenSans-Regular.ttf",
    "/usr/share/fonts/google-carlito-fonts/Carlito-Bold.ttf",
    "/usr/share/fonts/liberation-sans-fonts/LiberationSans-Bold.ttf",
    "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",
]

SANS_BOLD_CANDIDATES = [
    "/usr/share/fonts/open-sans/OpenSans-Bold.ttf",
    "/usr/share/fonts/google-carlito-fonts/Carlito-Bold.ttf",
    "/usr/share/fonts/liberation-sans-fonts/LiberationSans-Bold.ttf",
    "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",
]

# Crisp 5x7 uppercase/lowercase/digit/punctuation bitmap glyphs for retro pixel-art
# dialogue (each glyph is 7 rows of 5 bits; descender glyphs shift down 1-2 px).
PIXEL_FONT_5X7: Dict[str, Tuple[int, List[str]]] = {
    " ": (0, [".....", ".....", ".....", ".....", ".....", ".....", "....."]),
    ".": (0, [".....", ".....", ".....", ".....", ".....", ".##..", ".##.."]),
    ",": (1, [".....", ".....", ".....", ".....", ".....", ".##..", "..#.."]),
    "'": (0, ["..#..", "..#..", ".#...", ".....", ".....", ".....", "....."]),
    "!": (0, ["..#..", "..#..", "..#..", "..#..", "..#..", ".....", "..#.."]),
    "?": (0, [".###.", "#...#", "....#", "..##.", "..#..", ".....", "..#.."]),
    "-": (0, [".....", ".....", ".....", ".###.", ".....", ".....", "....."]),
    ":": (0, [".....", ".##..", ".##..", ".....", ".##..", ".##..", "....."]),
    "A": (0, [".###.", "#...#", "#...#", "#####", "#...#", "#...#", "#...#"]),
    "B": (0, ["####.", "#...#", "#...#", "####.", "#...#", "#...#", "####."]),
    "C": (0, [".####", "#....", "#....", "#....", "#....", "#....", ".####"]),
    "D": (0, ["####.", "#...#", "#...#", "#...#", "#...#", "#...#", "####."]),
    "E": (0, ["#####", "#....", "#....", "####.", "#....", "#....", "#####"]),
    "F": (0, ["#####", "#....", "#....", "####.", "#....", "#....", "#...."]),
    "G": (0, [".####", "#....", "#....", "#..##", "#...#", "#...#", ".####"]),
    "H": (0, ["#...#", "#...#", "#...#", "#####", "#...#", "#...#", "#...#"]),
    "I": (0, [".###.", "..#..", "..#..", "..#..", "..#..", "..#..", ".###."]),
    "J": (0, ["..###", "...#.", "...#.", "...#.", "#..#.", "#..#.", ".##.."]),
    "K": (0, ["#...#", "#..#.", "#.#..", "##...", "#.#..", "#..#.", "#...#"]),
    "L": (0, ["#....", "#....", "#....", "#....", "#....", "#....", "#####"]),
    "M": (0, ["#...#", "##.##", "#.#.#", "#...#", "#...#", "#...#", "#...#"]),
    "N": (0, ["#...#", "##..#", "#.#.#", "#..##", "#...#", "#...#", "#...#"]),
    "O": (0, [".###.", "#...#", "#...#", "#...#", "#...#", "#...#", ".###."]),
    "P": (0, ["####.", "#...#", "#...#", "####.", "#....", "#....", "#...."]),
    "Q": (0, [".###.", "#...#", "#...#", "#...#", "#.#.#", "#..#.", ".##.#"]),
    "R": (0, ["####.", "#...#", "#...#", "####.", "#.#..", "#..#.", "#...#"]),
    "S": (0, [".####", "#....", "#....", ".###.", "....#", "....#", "####."]),
    "T": (0, ["#####", "..#..", "..#..", "..#..", "..#..", "..#..", "..#.."]),
    "U": (0, ["#...#", "#...#", "#...#", "#...#", "#...#", "#...#", ".###."]),
    "V": (0, ["#...#", "#...#", "#...#", "#...#", ".#.#.", ".#.#.", "..#.."]),
    "W": (0, ["#...#", "#...#", "#...#", "#.#.#", "#.#.#", "##.##", "#...#"]),
    "X": (0, ["#...#", ".#.#.", "..#..", "..#..", "..#..", ".#.#.", "#...#"]),
    "Y": (0, ["#...#", "#...#", ".#.#.", "..#..", "..#..", "..#..", "..#.."]),
    "Z": (0, ["#####", "....#", "...#.", "..#..", ".#...", "#....", "#####"]),
    "a": (0, [".....", ".....", ".###.", "....#", ".####", "#...#", ".####"]),
    "b": (0, ["#....", "#....", "####.", "#...#", "#...#", "#...#", "####."]),
    "c": (0, [".....", ".....", ".####", "#....", "#....", "#....", ".####"]),
    "d": (0, ["....#", "....#", ".####", "#...#", "#...#", "#...#", ".####"]),
    "e": (0, [".....", ".....", ".###.", "#...#", "#####", "#....", ".####"]),
    "f": (0, ["..##.", ".#...", "####.", ".#...", ".#...", ".#...", ".#..."]),
    "g": (2, [".....", ".....", ".####", "#...#", ".####", "....#", ".###."]),
    "h": (0, ["#....", "#....", "####.", "#...#", "#...#", "#...#", "#...#"]),
    "i": (0, ["..#..", ".....", ".##..", "..#..", "..#..", "..#..", ".###."]),
    "j": (2, ["...#.", ".....", "..##.", "...#.", "...#.", "#..#.", ".##.."]),
    "k": (0, ["#....", "#....", "#..#.", "#.#..", "##...", "#.#..", "#..#."]),
    "l": (0, [".##..", "..#..", "..#..", "..#..", "..#..", "..#..", ".###."]),
    "m": (0, [".....", ".....", "##.#.", "#.#.#", "#.#.#", "#...#", "#...#"]),
    "n": (0, [".....", ".....", "####.", "#...#", "#...#", "#...#", "#...#"]),
    "o": (0, [".....", ".....", ".###.", "#...#", "#...#", "#...#", ".###."]),
    "p": (2, [".....", ".....", "####.", "#...#", "####.", "#....", "#...."]),
    "q": (2, [".....", ".....", ".####", "#...#", ".####", "....#", "....#"]),
    "r": (0, [".....", ".....", "#.##.", "##...", "#....", "#....", "#...."]),
    "s": (0, [".....", ".....", ".####", "#....", ".###.", "....#", "####."]),
    "t": (0, [".#...", ".#...", "####.", ".#...", ".#...", ".#...", "..##."]),
    "u": (0, [".....", ".....", "#...#", "#...#", "#...#", "#..##", ".##.#"]),
    "v": (0, [".....", ".....", "#...#", "#...#", "#...#", ".#.#.", "..#.."]),
    "w": (0, [".....", ".....", "#...#", "#...#", "#.#.#", "##.##", "#...#"]),
    "x": (0, [".....", ".....", "#...#", ".#.#.", "..#..", ".#.#.", "#...#"]),
    "y": (2, [".....", ".....", "#...#", "#...#", ".####", "....#", ".###."]),
    "z": (0, [".....", ".....", "#####", "...#.", "..#..", ".#...", "#####"]),
    "0": (0, [".###.", "#..##", "#.#.#", "#.#.#", "##..#", "#...#", ".###."]),
    "1": (0, ["..#..", ".##..", "..#..", "..#..", "..#..", "..#..", ".###."]),
    "2": (0, [".###.", "#...#", "....#", "..##.", ".#...", "#....", "#####"]),
    "3": (0, ["####.", "....#", "....#", ".###.", "....#", "....#", "####."]),
    "4": (0, ["#...#", "#...#", "#...#", "#####", "....#", "....#", "....#"]),
    "5": (0, ["#####", "#....", "####.", "....#", "....#", "#...#", ".###."]),
    "6": (0, [".###.", "#....", "#....", "####.", "#...#", "#...#", ".###."]),
    "7": (0, ["#####", "....#", "...#.", "..#..", ".#...", ".#...", ".#..."]),
    "8": (0, [".###.", "#...#", "#...#", ".###.", "#...#", "#...#", ".###."]),
    "9": (0, [".###.", "#...#", "#...#", ".####", "....#", "....#", ".###."]),
}


def resolve_font(candidates: Sequence[str], fallback_family: str, size: int) -> ImageFont.FreeTypeFont:
    """Resolve the first installed TTF font from candidate paths or fontconfig."""
    for path in candidates:
        if os.path.isfile(path):
            return ImageFont.truetype(path, size)
    fc_match = shutil.which("fc-match")
    if fc_match:
        out = subprocess.check_output([fc_match, "-f", "%{file}", fallback_family], text=True).strip()
        if out and os.path.isfile(out):
            return ImageFont.truetype(out, size)
    raise FileNotFoundError(f"Unable to locate system font for {fallback_family}")


def clean_lookup_token(raw_token: str) -> str:
    """Strip outer punctuation while preserving inner apostrophes/hyphens/symbols."""
    stripped = raw_token.strip(".,;:!?\"'()[]{}")
    return stripped if stripped else raw_token


def split_sentences(lines: Sequence[str]) -> List[str]:
    """Split joined lines into sentence strings matching terminal punctuation."""
    joined = " ".join(line.strip() for line in lines if line.strip())
    parts = [p.strip() for p in re.split(r"(?<=[.!?])\s+", joined) if p.strip()]
    return parts if parts else ([joined] if joined else [])


@dataclass
class RenderedWord:
    reading_index: int
    line_index: int
    raw_text: str
    clean_text: str
    bbox_px: Tuple[int, int, int, int]  # (x, y, w, h)


def tokenize_and_align_words(
    rendered_words: List[RenderedWord],
    sentences_text: List[str],
    img_w: int,
    img_h: int,
    roi_px: Tuple[int, int, int, int],
) -> Tuple[List[Dict[str, Any]], List[Dict[str, Any]], str]:
    """Build OcrSentence and OcrWord records with exact UTF-8 char offsets."""
    rx, ry, rw, rh = roi_px
    words_out: List[Dict[str, Any]] = []
    sentences_out: List[Dict[str, Any]] = []

    sent_idx = 0
    cursor = 0
    sent_word_ranges: Dict[int, List[int]] = {}

    for rw_obj in rendered_words:
        while sent_idx < len(sentences_text):
            s_txt = sentences_text[sent_idx]
            pos = s_txt.find(rw_obj.clean_text, cursor)
            if pos != -1:
                char_start = pos
                char_end = pos + len(rw_obj.clean_text)
                cursor = char_end
                break
            sent_idx += 1
            cursor = 0
        else:
            raise AssertionError(
                f"Failed to align word {rw_obj.clean_text!r} inside sentences {sentences_text!r}"
            )

        sent_word_ranges.setdefault(sent_idx, []).append(rw_obj.reading_index)
        x, y, w, h = rw_obj.bbox_px
        words_out.append(
            {
                "reading_index": rw_obj.reading_index,
                "line_index": rw_obj.line_index,
                "sentence_id": sent_idx,
                "raw_text": rw_obj.raw_text,
                "clean_text": rw_obj.clean_text,
                "char_start": char_start,
                "char_end": char_end,
                "bbox_px": {"x": x, "y": y, "w": w, "h": h},
                "bbox_norm": {
                    "x": round(x / img_w, 6),
                    "y": round(y / img_h, 6),
                    "w": round(w / img_w, 6),
                    "h": round(h / img_h, 6),
                },
                "bbox_roi_norm": {
                    "x": round((x - rx) / rw, 6),
                    "y": round((y - ry) / rh, 6),
                    "w": round(w / rw, 6),
                    "h": round(h / rh, 6),
                },
                "joined_from_hyphen": False,
            }
        )

    for s_id, s_txt in enumerate(sentences_text):
        indices = sent_word_ranges.get(s_id, [])
        word_range = [indices[0], indices[-1]] if indices else [0, 0]
        sentences_out.append(
            {
                "sentence_id": s_id,
                "text": s_txt,
                "word_range": word_range,
            }
        )

    full_text = " ".join(sentences_text)
    return words_out, sentences_out, full_text


def render_ttf_lines(
    canvas_rgba: Image.Image,
    lines: Sequence[Tuple[str, ImageFont.FreeTypeFont, Tuple[int, int, int, int], Tuple[int, int]]],
    shadow_color: Optional[Tuple[int, int, int, int]] = (0, 0, 0, 220),
    shadow_offset: Tuple[int, int] = (2, 2),
) -> List[RenderedWord]:
    """Draw multi-line TTF text with shadow and extract exact tight per-word bboxes."""
    draw = ImageDraw.Draw(canvas_rgba)
    words: List[RenderedWord] = []
    reading_idx = 0

    for line_idx, (line_text, font, fill_rgba, (lx, ly)) in enumerate(lines):
        if shadow_color is not None:
            draw.text(
                (lx + shadow_offset[0], ly + shadow_offset[1]),
                line_text,
                font=font,
                fill=shadow_color,
            )
        draw.text((lx, ly), line_text, font=font, fill=fill_rgba)

        for match in re.finditer(r"\S+", line_text):
            raw_tok = match.group(0)
            clean_tok = clean_lookup_token(raw_tok)
            x_prefix = lx + draw.textlength(line_text[: match.start()], font=font)
            bx0, by0, bx1, by1 = draw.textbbox((x_prefix, ly), raw_tok, font=font)
            wx = int(np.floor(bx0))
            wy = int(np.floor(by0))
            ww = max(1, int(np.ceil(bx1)) - wx)
            wh = max(1, int(np.ceil(by1)) - wy)
            words.append(
                RenderedWord(
                    reading_index=reading_idx,
                    line_index=line_idx,
                    raw_text=raw_tok,
                    clean_text=clean_tok,
                    bbox_px=(wx, wy, ww, wh),
                )
            )
            reading_idx += 1

    return words


def make_textured_dungeon_bg(
    width: int,
    height: int,
    seed: int,
    jitter_phase: float = 0.0,
) -> np.ndarray:
    """Create a busy textured RPG stone/torchlight BGR backdrop with optional jitter."""
    rng = np.random.default_rng(seed)

    # Multi-octave smooth Perlin-like rock & fog texture.
    acc = np.zeros((height, width), dtype=np.float32)
    for grid, weight in ((16, 0.50), (48, 0.30), (140, 0.20)):
        gh = max(4, height // grid)
        gw = max(4, width // grid)
        coarse = rng.uniform(0.0, 1.0, size=(gh, gw)).astype(np.float32)
        up = cv2.resize(coarse, (width, height), interpolation=cv2.INTER_CUBIC)
        acc += weight * up

    # Stone brick mortar seams.
    yy, xx = np.mgrid[0:height, 0:width].astype(np.float32)
    brick_y = (yy % 64) < 3
    row_id = (yy // 64).astype(np.int32)
    brick_x = ((xx + (row_id % 2) * 55) % 110) < 3
    mortar = (brick_y | brick_x).astype(np.float32) * 0.18

    # Warm flickering torch glow on left + cool moonlight accent on right.
    torch_cx = width * (0.23 + 0.015 * np.sin(jitter_phase))
    torch_cy = height * (0.34 + 0.012 * np.cos(jitter_phase * 1.3))
    torch_dist = np.sqrt((xx - torch_cx) ** 2 + (yy - torch_cy) ** 2)
    torch_glow = np.exp(-torch_dist / (width * 0.28)) * (0.85 + 0.12 * np.sin(jitter_phase * 2.1))

    moon_dist = np.sqrt((xx - width * 0.78) ** 2 + (yy - height * 0.24) ** 2)
    moon_glow = np.exp(-moon_dist / (width * 0.32)) * 0.55

    base = np.clip(acc * 0.65 - mortar + 0.14, 0.05, 0.95)
    bgr = np.zeros((height, width, 3), dtype=np.float32)
    bgr[:, :, 0] = base * 65 + moon_glow * 145 + torch_glow * 25
    bgr[:, :, 1] = base * 60 + moon_glow * 105 + torch_glow * 95
    bgr[:, :, 2] = base * 58 + moon_glow * 70 + torch_glow * 185

    # Floating glowing embers in upper 3D scene; soft defocused bokeh mist near bottom HUD.
    bokeh = np.zeros_like(bgr)
    for i in range(42):
        ex = int((rng.uniform(0, width) + jitter_phase * (18 + i % 7)) % width)
        ey = int((rng.uniform(0, height) - jitter_phase * (14 + i % 5)) % height)
        col = (60, 175, 255) if i % 2 == 0 else (210, 195, 160)
        if ey > int(height * 0.68):
            cv2.circle(bokeh, (ex, ey), 10, (col[0] * 0.25, col[1] * 0.25, col[2] * 0.25), -1, lineType=cv2.LINE_AA)
        else:
            rad = 2 if i % 3 == 0 else 1
            cv2.circle(bgr, (ex, ey), rad, col, -1, lineType=cv2.LINE_AA)
    bgr = bgr + cv2.GaussianBlur(bokeh, (21, 21), 6.0)

    return np.clip(bgr, 0, 255).astype(np.uint8)


def alpha_composite_box(
    bg_bgr: np.ndarray,
    box_rect: Tuple[int, int, int, int],
    box_bgr: Tuple[int, int, int],
    alpha: float,
    border_bgr: Tuple[int, int, int],
    border_thickness: int = 2,
) -> np.ndarray:
    """Composite a translucent box + crisp border onto a BGR image."""
    out = bg_bgr.copy()
    x, y, w, h = box_rect
    roi = out[y : y + h, x : x + w].astype(np.float32)
    fill = np.array(box_bgr, dtype=np.float32)[None, None, :]
    blended = roi * (1.0 - alpha) + fill * alpha
    out[y : y + h, x : x + w] = np.clip(blended, 0, 255).astype(np.uint8)
    if border_thickness > 0:
        cv2.rectangle(out, (x, y), (x + w - 1, y + h - 1), border_bgr, border_thickness)
    return out


def compute_sobel_mask_and_dhash(img_bgr: np.ndarray, roi_px: Tuple[int, int, int, int]) -> Tuple[np.ndarray, int]:
    """Compute ocr-and-selection.md §4.2 Sobel stroke mask M_t and 64-bit dHash."""
    rx, ry, rw, rh = roi_px
    crop = img_bgr[ry : ry + rh, rx : rx + rw]
    target_w = min(320, rw)
    target_h = max(16, int(round(rh * (target_w / rw))))
    small = cv2.resize(crop, (target_w, target_h), interpolation=cv2.INTER_AREA)
    max_luma = small.max(axis=2)
    gx = cv2.Sobel(max_luma, cv2.CV_16S, 1, 0, ksize=3)
    gy = cv2.Sobel(max_luma, cv2.CV_16S, 0, 1, ksize=3)
    grad = np.abs(gx) + np.abs(gy)
    mask = (grad > 35).astype(np.uint8)

    # 64-bit dHash on smoothed stroke-edge map M_t (invariant to slow background luminance shifts).
    edge_blur = cv2.GaussianBlur(mask.astype(np.float32) * 255.0, (5, 5), 0)
    tiny = cv2.resize(edge_blur, (9, 8), interpolation=cv2.INTER_AREA)
    bits = (tiny[:, 1:] > tiny[:, :-1]).flatten()
    dhash = 0
    for b in bits:
        dhash = (dhash << 1) | int(bool(b))
    return mask, dhash


def delta_edge(m1: np.ndarray, m2: np.ndarray) -> float:
    diff = float(np.abs(m1.astype(np.int16) - m2.astype(np.int16)).sum())
    denom = max(float(m1.sum()), float(m2.sum()), 20.0)
    return diff / denom


def hamming_dist(h1: int, h2: int) -> int:
    return (h1 ^ h2).bit_count()


def write_fixture_pair(
    name: str,
    img_bgr: np.ndarray,
    roi_px: Tuple[int, int, int, int],
    source_mode: str,
    words: List[Dict[str, Any]],
    sentences: List[Dict[str, Any]],
    full_text: str,
    extra: Optional[Dict[str, Any]] = None,
    output_dir: Path = FIXTURES_DIR,
) -> Dict[str, Any]:
    """Write PNG + ground-truth JSON manifest to output_dir."""
    png_path = output_dir / f"{name}.png"
    json_path = output_dir / f"{name}.json"
    cv2.imwrite(str(png_path), img_bgr)

    h, w = img_bgr.shape[:2]
    rx, ry, rw, rh = roi_px
    manifest: Dict[str, Any] = {
        "fixture_id": name,
        "image_file": png_path.name,
        "image_dimensions": {"w": w, "h": h},
        "source_mode": source_mode,
        "roi_px": {"x": rx, "y": ry, "w": rw, "h": rh},
        "roi_norm": {
            "x": round(rx / w, 6),
            "y": round(ry / h, 6),
            "w": round(rw / w, 6),
            "h": round(rh / h, 6),
        },
        "text": full_text,
        "sentences": sentences,
        "words": words,
    }
    if extra:
        manifest.update(extra)
    json_path.write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")
    return manifest


def generate_dark_rpg_subtitle(output_dir: Path = FIXTURES_DIR) -> Dict[str, Any]:
    w, h = 1280, 720
    bg = make_textured_dungeon_bg(w, h, seed=101, jitter_phase=0.2)
    roi_px = (140, 520, 1000, 148)
    boxed = alpha_composite_box(
        bg,
        roi_px,
        box_bgr=(18, 15, 22),
        alpha=0.70,
        border_bgr=(82, 130, 168),
        border_thickness=2,
    )

    pil_img = Image.fromarray(cv2.cvtColor(boxed, cv2.COLOR_BGR2RGBA))
    font = resolve_font(SERIF_FONT_CANDIDATES, "Noto Serif:Bold", 28)
    lines = [
        ("You've crossed the ancient threshold where oaths aren't", font, (244, 239, 226, 255), (180, 552)),
        ("merely spoken; they're wrought in ashes. Don't falter!", font, (244, 239, 226, 255), (180, 602)),
    ]
    rendered = render_ttf_lines(pil_img, lines)
    sentences_text = split_sentences([l[0] for l in lines])
    words, sentences, full_text = tokenize_and_align_words(rendered, sentences_text, w, h, roi_px)
    final_bgr = cv2.cvtColor(np.array(pil_img), cv2.COLOR_RGBA2BGR)

    return write_fixture_pair(
        "dark_rpg_subtitle",
        final_bgr,
        roi_px,
        "subtitle_watch",
        words,
        sentences,
        full_text,
        extra={"font_profile": "serif_antialiased", "notes": "Translucent dark RPG subtitle box over textured stone/torch scene"},
        output_dir=output_dir,
    )


def generate_pixel_retro_dialogue(output_dir: Path = FIXTURES_DIR) -> Dict[str, Any]:
    # Native 320x180 retro canvas upscaled 2x via nearest-neighbor to 640x360.
    nw, nh = 320, 180
    scale = 2
    canvas = np.zeros((nh, nw, 3), dtype=np.uint8)

    # Pixel-art brick wall + wooden floor.
    for y in range(nh):
        for x in range(nw):
            if y < 104:
                brick_row = y // 8
                mortar = (y % 8 == 0) or ((x + (brick_row % 2) * 8) % 16 == 0)
                if mortar:
                    canvas[y, x] = (34, 28, 38)
                else:
                    shade = ((x * 7 + y * 13) % 11) - 5
                    canvas[y, x] = (54 + shade, 45 + shade, 64 + shade)
            else:
                plank = y % 6 == 0
                canvas[y, x] = (28, 42, 62) if plank else (40, 60, 86)

    # Retro blue RPG dialogue box (native px).
    rx1, ry1, rw1, rh1 = 16, 114, 288, 52
    canvas[ry1 : ry1 + rh1, rx1 : rx1 + rw1] = (110, 42, 24)
    cv2.rectangle(canvas, (rx1, ry1), (rx1 + rw1 - 1, ry1 + rh1 - 1), (220, 232, 244), 1)
    cv2.rectangle(canvas, (rx1 + 2, ry1 + 2), (rx1 + rw1 - 3, ry1 + rh1 - 3), (120, 170, 210), 1)

    lines = [
        ("Beware the mire ahead, traveler.", rx1 + 10, ry1 + 11),
        ("Only a nimble parry can deflect the hydra's strike!", rx1 + 10, ry1 + 31),
    ]

    rendered: List[RenderedWord] = []
    reading_idx = 0
    for line_idx, (line_text, start_x, start_y) in enumerate(lines):
        # Compute word token spans in native coords, draw shadow + foreground pixel glyphs.
        cursor_x = start_x
        word_start_x: Optional[int] = None
        word_buf: List[str] = []
        word_y_min = start_y
        word_y_max = start_y + 7

        def flush_word(end_x: int) -> None:
            nonlocal reading_idx, word_start_x, word_buf, word_y_min, word_y_max
            if not word_buf or word_start_x is None:
                return
            raw_tok = "".join(word_buf)
            clean_tok = clean_lookup_token(raw_tok)
            wx = word_start_x * scale
            wy = word_y_min * scale
            ww = max(1, (end_x - word_start_x - 1) * scale)
            wh = max(1, (word_y_max - word_y_min) * scale)
            rendered.append(
                RenderedWord(
                    reading_index=reading_idx,
                    line_index=line_idx,
                    raw_text=raw_tok,
                    clean_text=clean_tok,
                    bbox_px=(wx, wy, ww, wh),
                )
            )
            reading_idx += 1
            word_start_x = None
            word_buf = []
            word_y_min = start_y + 9
            word_y_max = start_y

        word_y_min = start_y + 9
        word_y_max = start_y

        for ch in line_text:
            desc, rows = PIXEL_FONT_5X7[ch]
            if ch == " ":
                flush_word(cursor_x)
                cursor_x += 4
                continue
            if word_start_x is None:
                word_start_x = cursor_x
            active_cols = [c_idx for row_str in rows for c_idx, bit in enumerate(row_str) if bit == "#"]
            min_col = min(active_cols) if active_cols else 0
            max_col = max(active_cols) if active_cols else 2
            glyph_width = max_col - min_col + 1
            glyph_y = start_y + desc
            for r_idx, row_str in enumerate(rows):
                for c_idx, bit in enumerate(row_str):
                    if bit == "#":
                        py = glyph_y + r_idx
                        px = cursor_x + (c_idx - min_col)
                        if 0 <= py + 1 < nh and 0 <= px + 1 < nw:
                            canvas[py + 1, px + 1] = (18, 12, 16)
                        if 0 <= py < nh and 0 <= px < nw:
                            canvas[py, px] = (240, 248, 255)
                        word_y_min = min(word_y_min, py)
                        word_y_max = max(word_y_max, py + 1)
            cursor_x += glyph_width + 1
            word_buf.append(ch)
        flush_word(cursor_x)

    upscaled = cv2.resize(canvas, (nw * scale, nh * scale), interpolation=cv2.INTER_NEAREST)
    roi_px = (rx1 * scale, ry1 * scale, rw1 * scale, rh1 * scale)
    sentences_text = split_sentences([l[0] for l in lines])
    words, sentences, full_text = tokenize_and_align_words(
        rendered, sentences_text, nw * scale, nh * scale, roi_px
    )

    return write_fixture_pair(
        "pixel_retro_dialogue",
        upscaled,
        roi_px,
        "subtitle_watch",
        words,
        sentences,
        full_text,
        extra={
            "font_profile": "pixel",
            "native_resolution": {"w": nw, "h": nh},
            "pixel_scale": scale,
            "notes": "2x nearest-neighbor scaled 5x7 pixel font (14px glyph height); preprocessor should apply integer nearest-neighbor upscale",
        },
        output_dir=output_dir,
    )


def generate_neon_hud_tooltip(output_dir: Path = FIXTURES_DIR) -> Dict[str, Any]:
    w, h = 1280, 720
    rng = np.random.default_rng(303)
    # Dark sci-fi / action-RPG metallic inventory screen backdrop.
    yy, xx = np.mgrid[0:h, 0:w].astype(np.float32)
    grid = (((xx % 48) < 1) | ((yy % 48) < 1)).astype(np.float32) * 14.0
    bg = np.zeros((h, w, 3), dtype=np.uint8)
    bg[:, :, 0] = np.clip(28 + grid + rng.integers(0, 6, (h, w)), 0, 255)
    bg[:, :, 1] = np.clip(22 + grid * 0.8 + rng.integers(0, 6, (h, w)), 0, 255)
    bg[:, :, 2] = np.clip(18 + grid * 0.5 + rng.integers(0, 6, (h, w)), 0, 255)

    roi_px = (320, 175, 680, 250)
    boxed = alpha_composite_box(
        bg,
        roi_px,
        box_bgr=(24, 16, 10),
        alpha=0.88,
        border_bgr=(255, 224, 34),  # Bright cyan BGR
        border_thickness=2,
    )
    # Top neon accent rule inside tooltip card.
    cv2.line(boxed, (344, 232), (976, 232), (180, 145, 28), 2)

    pil_img = Image.fromarray(cv2.cvtColor(boxed, cv2.COLOR_BGR2RGBA))
    font_hdr = resolve_font(SANS_BOLD_CANDIDATES, "Open Sans:Bold", 24)
    font_body = resolve_font(SANS_FONT_CANDIDATES, "Open Sans:SemiBold", 22)

    cyan = (48, 235, 255, 255)
    amber = (255, 192, 56, 255)
    ice_white = (228, 245, 255, 255)

    lines = [
        ("AEGIS COUNTER: RUNE ARTIFACT", font_hdr, cyan, (346, 196)),
        ("Parry grants +25% Poise Damage on cooldown.", font_body, amber, (346, 254)),
        ("Stamina cost: 18 | Cooldown: 4.5s | Crit Proc: +12%", font_body, cyan, (346, 304)),
        ("Stacks up to 3x when dodging within 120ms iframes.", font_body, ice_white, (346, 354)),
    ]
    # Note: '|' separator in line 2 has punctuation/symbol behavior; use clean '/' or '-' or keep '|' excluded from words?
    # Let's replace '|' with clean prose separators ';' or '/' or commas? Wait: checking clean_lookup_token for '|':
    # Actually keeping plain words like "Stamina cost: 18, Cooldown: 4.5s, Crit Proc: +12%" ensures every token aligns to a clean word without empty symbol tokens!
    lines[2] = ("Stamina cost: 18, Cooldown: 4.5s, Crit Proc: +12%", font_body, cyan, (346, 304))

    rendered = render_ttf_lines(pil_img, lines, shadow_color=(0, 0, 0, 200), shadow_offset=(1, 1))
    sentences_text = [
        "AEGIS COUNTER: RUNE ARTIFACT",
        "Parry grants +25% Poise Damage on cooldown.",
        "Stamina cost: 18, Cooldown: 4.5s, Crit Proc: +12%",
        "Stacks up to 3x when dodging within 120ms iframes.",
    ]
    words, sentences, full_text = tokenize_and_align_words(rendered, sentences_text, w, h, roi_px)
    final_bgr = cv2.cvtColor(np.array(pil_img), cv2.COLOR_RGBA2BGR)

    return write_fixture_pair(
        "neon_hud_tooltip",
        final_bgr,
        roi_px,
        "screen_snip",
        words,
        sentences,
        full_text,
        extra={
            "font_profile": "neon_hud_sans",
            "required_phrase": "Parry grants +25% Poise Damage on cooldown",
            "notes": "Bright cyan and amber HUD tooltip testing colored max(R,G,B) luminance preservation",
        },
        output_dir=output_dir,
    )


def generate_typewriter_sequence(output_dir: Path = FIXTURES_DIR) -> List[Dict[str, Any]]:
    w, h = 1280, 720
    roi_px = (180, 540, 920, 118)
    font = resolve_font(SERIF_FONT_CANDIDATES, "Noto Serif:SemiBold", 28)

    steps = [
        ("typewriter_seq_01", 1000, 0.0, "The ancient dragon"),
        ("typewriter_seq_02", 1180, 0.55, "The ancient dragon awakens"),
        ("typewriter_seq_03", 1360, 1.10, "The ancient dragon awakens from its slumber."),
    ]

    manifests: List[Dict[str, Any]] = []
    masks: List[np.ndarray] = []
    hashes: List[int] = []

    for idx, (fid, ts_ms, phase, text_line) in enumerate(steps):
        bg = make_textured_dungeon_bg(w, h, seed=404, jitter_phase=phase)
        boxed = alpha_composite_box(
            bg,
            roi_px,
            box_bgr=(16, 16, 22),
            alpha=0.80,
            border_bgr=(115, 118, 130),
            border_thickness=1,
        )
        pil_img = Image.fromarray(cv2.cvtColor(boxed, cv2.COLOR_BGR2RGBA))
        rendered = render_ttf_lines(
            pil_img,
            [(text_line, font, (242, 240, 234, 255), (212, 580))],
        )
        sentences_text = [text_line]
        words, sentences, full_text = tokenize_and_align_words(
            rendered, sentences_text, w, h, roi_px
        )
        final_bgr = cv2.cvtColor(np.array(pil_img), cv2.COLOR_RGBA2BGR)
        mask, dhash = compute_sobel_mask_and_dhash(final_bgr, roi_px)
        masks.append(mask)
        hashes.append(dhash)

        extra = {
            "timestamp_ms": ts_ms,
            "sequence_id": "typewriter_seq",
            "sequence_index": idx,
            "is_stream_update": idx > 0,
            "replaces_fixture_id": steps[idx - 1][0] if idx > 0 else None,
            "dhash_hex": f"{dhash:016x}",
            "stroke_density": round(float(mask.mean()), 6),
        }
        manifests.append(
            write_fixture_pair(
                fid,
                final_bgr,
                roi_px,
                "subtitle_watch",
                words,
                sentences,
                full_text,
                extra=extra,
                output_dir=output_dir,
            )
        )

    # Also evaluate a jitter-only control (same scene seed=404, same text as frame 03,
    # shifted torch/ember jitter_phase) to confirm Sobel M_t + dHash stays stable.
    bg_ctrl = make_textured_dungeon_bg(w, h, seed=404, jitter_phase=1.85)
    boxed_ctrl = alpha_composite_box(
        bg_ctrl, roi_px, box_bgr=(16, 16, 22), alpha=0.80, border_bgr=(115, 118, 130), border_thickness=1
    )
    pil_ctrl = Image.fromarray(cv2.cvtColor(boxed_ctrl, cv2.COLOR_BGR2RGBA))
    render_ttf_lines(pil_ctrl, [(steps[2][3], font, (242, 240, 234, 255), (212, 580))])
    ctrl_bgr = cv2.cvtColor(np.array(pil_ctrl), cv2.COLOR_RGBA2BGR)
    ctrl_mask, ctrl_hash = compute_sobel_mask_and_dhash(ctrl_bgr, roi_px)

    def _common_prefix_len(a: str, b: str) -> int:
        n = 0
        for ca, cb in zip(a, b):
            if ca != cb:
                break
            n += 1
        return n

    cp12 = _common_prefix_len(steps[0][3], steps[1][3])
    cp23 = _common_prefix_len(steps[1][3], steps[2][3])

    seq_summary = {
        "sequence_id": "typewriter_seq",
        "source_mode": "subtitle_watch",
        "roi_norm": manifests[0]["roi_norm"],
        "frames": [
            {"fixture_id": m["fixture_id"], "timestamp_ms": m["timestamp_ms"], "text": m["text"]}
            for m in manifests
        ],
        "transitions": {
            "01_to_02": {
                "delta_edge": round(delta_edge(masks[0], masks[1]), 6),
                "dhash_hamming": hamming_dist(hashes[0], hashes[1]),
                "prefix_of_prev_ratio": round(cp12 / len(steps[0][3]), 4),
                "len_growth_ratio": round(len(steps[0][3]) / len(steps[1][3]), 4),
            },
            "02_to_03": {
                "delta_edge": round(delta_edge(masks[1], masks[2]), 6),
                "dhash_hamming": hamming_dist(hashes[1], hashes[2]),
                "prefix_of_prev_ratio": round(cp23 / len(steps[1][3]), 4),
                "len_growth_ratio": round(len(steps[1][3]) / len(steps[2][3]), 4),
            },
            "03_jitter_control": {
                "delta_edge": round(delta_edge(masks[2], ctrl_mask), 6),
                "dhash_hamming": hamming_dist(hashes[2], ctrl_hash),
            },
        },
    }
    (output_dir / "typewriter_seq.json").write_text(
        json.dumps(seq_summary, indent=2) + "\n", encoding="utf-8"
    )
    return manifests


def generate_drm_black_frame(output_dir: Path = FIXTURES_DIR) -> Dict[str, Any]:
    w, h = 1280, 720
    rng = np.random.default_rng(777)
    # Near-black frame (HDCP/DRM output): pixel values in {0, 1, 2}, stddev < 1.0.
    frame = rng.integers(0, 3, size=(h, w, 3), dtype=np.uint8)
    gray = cv2.cvtColor(frame, cv2.COLOR_BGR2GRAY)
    mean_luma = float(gray.mean())
    stddev_luma = float(gray.std())
    assert mean_luma < 3.0 and stddev_luma < 1.0

    return write_fixture_pair(
        "drm_black_frame",
        frame,
        (0, 0, w, h),
        "subtitle_watch",
        words=[],
        sentences=[],
        full_text="",
        extra={
            "is_black_frame": True,
            "expected_capture_status": "drm_black_frame",
            "luma_mean": round(mean_luma, 4),
            "luma_stddev": round(stddev_luma, 4),
        },
        output_dir=output_dir,
    )


def verify_fixtures(output_dir: Path = FIXTURES_DIR) -> Dict[str, Any]:
    """Validate all generated fixture PNGs and ground-truth JSON invariants."""
    expected_names = [
        "dark_rpg_subtitle",
        "pixel_retro_dialogue",
        "neon_hud_tooltip",
        "typewriter_seq_01",
        "typewriter_seq_02",
        "typewriter_seq_03",
        "drm_black_frame",
    ]
    checked: Dict[str, Any] = {}
    for name in expected_names:
        png_path = output_dir / f"{name}.png"
        json_path = output_dir / f"{name}.json"
        if not png_path.is_file() or not json_path.is_file():
            raise FileNotFoundError(f"Missing fixture files for {name}")
        img = cv2.imread(str(png_path), cv2.IMREAD_COLOR)
        if img is None:
            raise ValueError(f"Failed to read {png_path}")
        data = json.loads(json_path.read_text(encoding="utf-8"))
        ih, iw = img.shape[:2]
        assert data["image_dimensions"] == {"w": iw, "h": ih}
        assert data["source_mode"] in ("subtitle_watch", "screen_snip", "cursor_snip")
        rn = data["roi_norm"]
        for k in ("x", "y", "w", "h"):
            assert 0.0 <= rn[k] <= 1.0

        sents = {s["sentence_id"]: s for s in data["sentences"]}
        for idx, word in enumerate(data["words"]):
            assert word["reading_index"] == idx
            s_txt = sents[word["sentence_id"]]["text"]
            assert s_txt[word["char_start"] : word["char_end"]] == word["clean_text"], (
                f"{name}: offset mismatch for {word['clean_text']!r}"
            )
            bx = word["bbox_px"]
            assert bx["w"] > 0 and bx["h"] > 0
            assert 0 <= bx["x"] and bx["x"] + bx["w"] <= iw
            assert 0 <= bx["y"] and bx["y"] + bx["h"] <= ih
        checked[name] = {
            "dims": [iw, ih],
            "word_count": len(data["words"]),
            "sentence_count": len(data["sentences"]),
            "source_mode": data["source_mode"],
        }

    seq = json.loads((output_dir / "typewriter_seq.json").read_text(encoding="utf-8"))
    t12 = seq["transitions"]["01_to_02"]
    t23 = seq["transitions"]["02_to_03"]
    tctrl = seq["transitions"]["03_jitter_control"]
    assert t12["delta_edge"] > 0.018, f"Expected 01->02 delta_edge > 0.018, got {t12}"
    assert t23["delta_edge"] > 0.018, f"Expected 02->03 delta_edge > 0.018, got {t23}"
    assert tctrl["delta_edge"] <= 0.006, f"Expected jitter control delta_edge <= 0.006, got {tctrl}"
    assert tctrl["dhash_hamming"] <= 1, f"Expected jitter control dhash_hamming <= 1, got {tctrl}"
    assert t12["prefix_of_prev_ratio"] >= 0.75
    assert t23["prefix_of_prev_ratio"] >= 0.75

    drm = json.loads((output_dir / "drm_black_frame.json").read_text(encoding="utf-8"))
    assert drm["luma_stddev"] < 1.0

    return {"verified_fixtures": checked, "typewriter_transitions": seq["transitions"]}


def main() -> int:
    parser = argparse.ArgumentParser(description="Generate LexiGame synthetic OCR test fixtures")
    parser.add_argument(
        "--verify-only",
        action="store_true",
        help="Verify existing fixtures without regenerating",
    )
    parser.add_argument(
        "--output-dir",
        type=Path,
        default=FIXTURES_DIR,
        help="Destination directory for generated fixtures",
    )
    args = parser.parse_args()
    out_dir: Path = args.output_dir
    out_dir.mkdir(parents=True, exist_ok=True)

    if not args.verify_only:
        generate_dark_rpg_subtitle(out_dir)
        generate_pixel_retro_dialogue(out_dir)
        generate_neon_hud_tooltip(out_dir)
        generate_typewriter_sequence(out_dir)
        generate_drm_black_frame(out_dir)

    summary = verify_fixtures(out_dir)
    if not args.verify_only:
        (out_dir / "index.json").write_text(
            json.dumps(summary, indent=2) + "\n", encoding="utf-8"
        )
    print(json.dumps(summary, indent=2))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
