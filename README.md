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

## Measured Benchmark — Schubert D.667 (`fixtures/d667_scan.pdf`, pages 17–18)

Hardware: 22-thread Linux CPU (RTX 4060 Laptop GPU present; v0.2.0 uses pure CPU `rayon`).
Input: 5200×7100 1-bit CCITT G4 600 DPI Breitkopf/Dover scan (`Andante`, F major, 3/4, 5 staves).
Ground truth: `fixtures/musicnet_1727_labels.csv` (Schubert D.667 II. Andante, m.1–32).

| Metric | Audiveris 5.11.0 | `faster-audiveris` v0.1 | `faster-audiveris` v0.2.0 |
| --- | ---: | ---: | ---: |
| Wall time (2 pages) | 67.00 s (33.5 s/pg) | 0.348 s (0.174 s/pg) | **0.239 s (0.120 s/pg)** |
| Speedup | 1.0× | 192.8× | **280.1×** |
| Stage breakdown | — | — | extract 114.0 ms, preprocess 18.1 ms, staff 18.0 ms, segment 32.1 ms, recognize 53.0 ms, solve 1.7 ms, export 3.3 ms |
| 10-page scaling (`17–26`) | ~335 s (est.) | 1.221 s (191/200 staves) | **0.910 s (0.091 s/pg, 40 sys, 200/200 staves, 202 meas)** |
| Systems / Staves / Measures | 8 / 40 / 32 | 8 / 40 / 32 | **8 / 40 / 32** (exact: `5+6+6+3` + `3+3+3+3`) |
| Logical parts | 4 (`Voice, Voice, Voice, Piano`) | 4 (`Violin, Viola, Violoncello, Piano`) | **4 (`Violin, Viola, Violoncello, Piano`)** |
| Measure-duration validity | 55/128 (43.0%) | 128/128 (100.0%) | **128/128 (100.0%)** |
| Duration/type mismatches | 0 | 507 (20.1%) | **0 (0.0%)** |
| Unclosed wedges | 0 | 21 | **0** |
| Piano LH m.1 inline `G2` clef | Missed (read bass!) | Missed | **Detected (`B+T*`)** |
| Exact-MIDI F1 vs MusicNet 1727 | 0.724 (P 0.797 / R 0.663) | 0.496 (P 0.374 / R 0.738) | **0.672 (P 0.747 / R 0.611)** |
| Pitch-class F1 vs MusicNet 1727 | 0.769 | 0.547 | **0.706 (P 0.785 / R 0.642)** |
| Per-part exact-MIDI F1 (MusicNet) | — | — | **Vln 0.619, Vla 0.806, Vc 0.559, Pno 0.674** |
| False positives vs MusicNet 1727 | 206 | 1,512 | **253 (6.0× fewer)** |
| Pitch F1 vs Audiveris 5.11.0 | 1.000 | 0.520 | **0.673** *(lower on P4 only because LH m.1–5 is fixed)* |
| Key signatures detected | F (`-1`), A (`+3`) | F (`-1`, m.1), A (`+3`, m.24) | **F (`-1`, m.1), A (`+3`, m.24)** |
| Initial clefs | `G2, C3, F4, G2, F4` | `G2, C3, F4, G2, F4` | **`G2, C3, F4, G2, F4`** (exact) |
| Clef tags (incl. changes) | 7 | 7 | **8** (incl. 3 inline: LH m.1 `G2`, Vc m.30 `G2`, etc.) |
| Notes (incl. chord tones) | 1,016 | 2,414 | **999** |
| Chords (`<chord/>`) | 86 | 1,063 | **37** |
| Rests | 66 | 104 | 145 |
| Beams (secondary+ `>=2`) | 1,031 (354) | 746 (0) | **1,205 (505)** |
| Accidentals | 86 | 127 | **78** |
| Dots | 71 | 348 | **61** (raw 35 / xml 61) |
| Trill marks | 14 | 44 | **18** (raw 20 / xml 18) |
| Dynamics | 34 | 29 | **30** |
| Wedges (hairpins, start+stop) | 24 | 21 | **40** (20 closed pairs) |
| Slurs | 293 | 226 | 153 |

Evaluate any generated `.musicxml`/`.mxl` with the included script:

```bash
python3 scripts/eval_omr.py out/d667_p17_18.musicxml \
  --baseline fixtures/d667_p17_18_audiveris_baseline.mxl \
  --musicnet-csv fixtures/musicnet_1727_labels.csv
```

## Status — v0.2.0 Complete (ML-Backed Accuracy Deferred to v0.3)

What works accurately in v0.2.0:
- Lossless `pdfimages` P4 PBM extraction + automatic `pdftoppm` fallback (~0.091 s/pg at 10-page scale).
- Top-edge `step_y=1` deskew eliminating Moiré aliasing (detected `-0.150°` to `-0.350°` across D.667 p.17–26, where v0.1 reported `0.000°`).
- 5-strip staff detection with single-peak-per-strip consensus, best-window scoring, missing interior line interpolation, and center-out rigidly parallel curve tracking: **200/200 staves (100.0%)** on p.17–26, plus monotonic DP `staff_slots` alignment for damaged pages.
- Opening-header inline `G2` treble clef detection catching **Piano LH m.1 (`B+T*`)** — fixing m.1–5 where Audiveris 5.11.0 missed the clef and jumped Piano F1 from `0.636 -> 0.674`.
- Exact-duration DP quantization, legal rest decomposition, multi-level beaming (`number="1..3"` + hooks), mid-measure inline clef placement, closed hairpin wedges, and paired `<tuplet>` notations: **128/128 (100.0%)** valid measures, **0** duration/type mismatches, **0** unclosed wedges.
- **0.806 exact-MIDI F1 on Viola**, **0.672 overall exact-MIDI F1** (`0.706` pitch-class F1) against MusicNet 1727 — **6.0× fewer false positives** than v0.1 (`1,512 -> 253`).

Planned for **v0.3** (ML-backed OMR):
- **ONNX glyph & symbol classifier (`ort` + RTX 4060 GPU)**: Push exact-MIDI recall (`0.611 -> 0.85+`) and F1 (`0.672 -> 0.85+`) past Audiveris (`0.724`), especially on dense 16th/32nd figuration, octave doublings, and chords (`37` vs `86`).
- **Printed text OCR**: Instrument names, tempos (`Andante.`), and expression markings (`decresc.`).
- **Multi-movement evaluation**: Extend `scripts/eval_omr.py` across `musicnet_1727..1730` and additional engraved corpora.
