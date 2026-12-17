# LexiGame Synthetic OCR & Selection Test Fixtures

Generated deterministically by `generate_fixtures.py` (Python 3 + OpenCV + NumPy + Pillow).

## Verification & Regeneration

- Verify existing fixtures read-only:
  ```bash
  /usr/bin/python3 tests/fixtures/generate_fixtures.py --verify-only
  ```
- Regenerate all PNGs and ground-truth JSON manifests:
  ```bash
  /usr/bin/python3 tests/fixtures/generate_fixtures.py
  ```

## Fixtures

| Fixture | Dimensions | `source_mode` | Purpose |
| :--- | :--- | :--- | :--- |
| `dark_rpg_subtitle.png` | `1280x720` | `subtitle_watch` | Translucent dark dialogue box over textured stone/torchlight background; multi-line serif RPG text with contractions & punctuation |
| `pixel_retro_dialogue.png` | `640x360` | `subtitle_watch` | Crisp 5x7 retro bitmap pixel font scaled 2x (`14px` glyph height) requiring integer nearest-neighbor upscaling |
| `neon_hud_tooltip.png` | `1280x720` | `screen_snip` | Bright cyan/amber action-RPG tooltip (`"Parry grants +25% Poise Damage on cooldown"`) testing max-channel color preservation & stats |
| `typewriter_seq_01..03.png` | `1280x720` | `subtitle_watch` | 3 progressive typewriter frames (`1000`, `1180`, `1360` ms) over shimmering translucent scene + `typewriter_seq.json` Sobel `M_t`/dHash/prefix-merge measurements |
| `drm_black_frame.png` | `1280x720` | `subtitle_watch` | Near-black HDCP/DRM frame (`luma_stddev < 1.0`, `luma_mean < 2.0`) |

## Ground-Truth JSON Schema

Each `<name>.json` aligns with `lexigame_types::ocr` (Seams 2–3):
- `text`: Full concatenated expected text
- `source_mode`: `"subtitle_watch"` | `"screen_snip"` | `"cursor_snip"`
- `roi_norm` / `roi_px`: Target dialogue/tooltip region in normalized `[0, 1]` and pixel coords
- `sentences[]`: `{ sentence_id, text, word_range: [first_reading_index, last_reading_index] }` (inclusive)
- `words[]`: `{ reading_index, line_index, sentence_id, raw_text, clean_text, char_start, char_end, bbox_px, bbox_norm, bbox_roi_norm, joined_from_hyphen }`
  - `char_start..char_end` are 0-based Unicode scalar offsets inside `sentences[sentence_id].text` matching `clean_text`.
  - `bbox_norm` is normalized to the full frame; `bbox_roi_norm` is normalized inside `roi_px`.
