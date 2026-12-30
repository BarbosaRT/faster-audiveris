# `faster-audiveris`

Blazing-fast, parallel Rust OMR engine (`PDF / PBM / PGM / PNG -> MusicXML 4.0`) designed for multi-staff chamber and orchestral scans.

See [PLAN.md](PLAN.md) for the full architecture, dataflow, and Phase 2–5 roadmap.

## Build & Test

Requires Rust (`rustc`/`cargo`, tested with `1.101.0`) and Poppler CLI tools (`pdfimages`, fallback `pdftoppm`) for PDF input.

```bash
cargo test
cargo build --release
```

## Usage

```bash
# Convert PDF pages 17-18 to MusicXML 4.0 (.musicxml + .mxl) and benchmark against Audiveris 5.11.0
./target/release/faster-audiveris \
  --input score.pdf \
  --pages 17-18 \
  --output out/d667_p17_18.musicxml \
  --mxl-output out/d667_p17_18.mxl \
  --benchmark-against audiveris_baseline.mxl \
  --baseline-seconds 67.0 \
  --json-report out/benchmark_d667.json \
  --verbose
```

Key flags:
- `--input <path>`: PDF or image (`pbm`, `pgm`, `png`).
- `--pages <spec>`: 1-based page range/list (`17-18`, `1,3,5`).
- `--output <path>`: `.musicxml` or `.mxl` output path.
- `--mxl-output <path>`: optional additional compressed `.mxl` output.
- `--dpi <N>`: rasterization DPI for `pdftoppm` fallback (default `300`).
- `--keep-600dpi`: disable automatic 2×2 downsampling of 600 DPI 1-bit scans.
- `--skip-deskew`: disable automatic projection-variance skew correction.
- `--benchmark-against <baseline.mxl>`: parse & compare against a baseline MusicXML/MXL.

## Measured Benchmark — Schubert D.667 (`IMSLP262744`, pages 17–18)

Hardware: 22-thread Linux CPU (RTX 4060 Laptop GPU present; v0.1 uses pure CPU `rayon`).
Input: 5200×7100 1-bit CCITT G4 600 DPI Breitkopf/Dover scan (`Andante`, F major, 3/4, 5 staves).

| Metric | Audiveris 5.11.0 | `faster-audiveris` v0.1 |
| --- | ---: | ---: |
| Wall time (2 pages) | 67.00 s (33.5 s/pg) | **0.348 s** (**0.174 s/pg**) |
| Speedup | 1.0× | **192.8×** |
| Stage breakdown | — | extract 175.6 ms, preprocess 33.8 ms, staff 23.3 ms, segment 58.8 ms, recognize 60.8 ms, solve 1.0 ms, export 8.0 ms |
| 10-page scaling (`17–26`) | ~335 s (est.) | **1.221 s** (**0.122 s/pg**, 40 sys, 191/200 staves, 205 meas) |
| Systems / Staves / Measures | 8 / 40 / 32 | **8 / 40 / 32** (exact: `5+6+6+3` + `3+3+3+3`) |
| Logical parts | 4 (`Voice, Voice, Voice, Piano`) | **4 (`Violin, Viola, Violoncello, Piano`)** |
| Logical staves | 5 | **5** |
| Measure-duration validity | 55/128 (43.0%) | **128/128 (100.0%)** |
| Invalid-duration measures | 73 (122 `Voice excess` warnings) | **0** |
| Runtime exceptions (`KeyInter`) | 2 `NumberFormatException` | **0** |
| Key signatures detected | F major (`-1`), A major (`+3`) | **F major (`-1`, m.1), A major (`+3`, m.24)** |
| Initial clefs | `G2, C3, F4, G2, F4` | **`G2, C3, F4, G2, F4`** (exact) |
| Clef tags (incl. changes) | 7 (LH m.6 `G2`, m.19 `F4`) | **7** (LH m.6 `G2`, m.19 `F4`) |
| Notes (incl. chord tones) | 1,016 | 2,414 *(~2× over-detection)* |
| Chords (`<chord/>`) | 86 | 1,063 *(spurious chord tones remain)* |
| Rests | 66 | 104 |
| Beams | 1,031 | 746 |
| Accidentals | 86 | 127 |
| Dots | 71 | 348 *(over-fires)* |
| Trill marks | 14 | 44 *(over-fires)* |
| Dynamics | 34 | **29** |
| Wedges (hairpins) | 24 | **21** |
| Slurs | 293 | **226** |

## Current Accuracy Status (Honest Assessment)

What works accurately today:
- Fast lossless `pdfimages` P4 PBM extraction + automatic `pdftoppm` fallback.
- Mixed-scale per-staff adaptive tracking (~13 px string vs ~18 px piano interline in the same system) and left connecting-barline system separation.
- Curly piano brace `{` detection, canonical chamber part naming (`Violin`, `Viola`, `Violoncello`, `Piano`), and exact 32/32 measure segmentation across p.17–18.
- Leading clefs, initial F major (`-1`), modulation to A major (`+3` at m.24 without exceptions), `3/4` time signature, and mid-score Piano LH clef changes (m.6, m.19).
- Exact-rational voice closure guaranteeing **100.0% valid-duration measures** (`0` overflow bugs) and valid MusicXML 4.0.3 `.musicxml`/`.mxl` output.

What remains to beat Audiveris end-to-end on full note/symbol accuracy:
- **ML glyph classifier (Phase 2 — ONNX / `ort` + RTX 4060 GPU)**: The current classical geometric detector over-detects chord tones (`2,414` notes vs `1,016`), augmentation dots (`348` vs `71`), and trills (`44` vs `14`), causing `146/160` staff-measures on D.667 p.17–18 to rely on the duration closure solver.
- **Inline cue treble clef right after `3/4` in Piano LH m.1**: The solver handles inline mid-measure clefs (unit-tested), but the pixel detector still misses the cue treble clef in m.1 (both `faster-audiveris` and Audiveris switch at m.6).
- **Multi-page staff robustness**: On pages 17–26, 191/200 staves were detected (9 missed on a page outside 17–18).
- **Printed text OCR**: Instrument names/tempos (`Andante.`, `decresc.`) are currently inferred structurally rather than OCR'd.
