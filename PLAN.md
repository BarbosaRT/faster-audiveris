# `faster-audiveris` — Architecture & Benchmark Plan

## 1. Objective

Build a high-speed, parallel, accurate Rust OMR engine converting scanned PDF/image scores into clean **MusicXML 4.0** (`.musicxml` and `.mxl`), targeting:

- **>= 5x–10x speedup** over Audiveris 5.11.0 (aiming for 15x–40x on crisp 300–600 DPI scans on multi-core CPUs).
- **100% measure-duration validity** (`0` `Voice excess / too long` bugs).
- **Higher structural & clef accuracy** on multi-staff chamber music scans (indented opening systems, mixed string/piano staff scales, inline mid-measure clef changes, key cancellations without `NumberFormatException`, grand-staff piano brace detection, octave doublings, and canonical instrument ordering).

### Reference Baseline (Audiveris 5.11.0)

Test input: `IMSLP262744-PMLP10129-Schubert,_Franz-Complete_Chamber_Music_Breitkopf-Dover_For_Pianoforte_and_Strings_01_D.667_scan.pdf`, pages **17–18** (`Andante`, F major, 3/4, 5 staves: Violin, Viola, Violoncello, Piano RH, Piano LH; native images: 5200×7100 1-bit CCITT G4 at 600 DPI).

| Metric | Audiveris 5.11.0 | `faster-audiveris` Target |
| --- | --- | --- |
| Wall time (2 pages) | **67 s** (33.5 s/page; ~28 min / 50 pg) | **< 6.7 s** (goal: **< 2 s**, >30x) |
| Logical parts | 4 (`Voice`, `Voice`, `Voice`, `Piano`) | 4 (`Violin`, `Viola`, `Violoncello`, `Piano`) |
| Systems / Staves / Measures | 8 / 40 / 32 | 8 / 40 / 32 (exact) |
| Measure-duration validity | 55/128 (**43.0%**) | 128/128 (**100.0%**) |
| `Voice excess / too long` warnings | **122** (~3.8/measure) | **0** |
| Exceptions (`KeyInter`) | **2** `NumberFormatException` | **0** |
| Piano LH m.1–2 inline treble clef | Missed (read A2 instead of F4) | Detected from pixels |
| Piano RH m.1–2 octave doubling | Missed (`F5` instead of `F4+F5`) | Preserved per stem chord |

## 2. Pipeline Architecture

```mermaid
flowchart LR
    A["PDF / PNG / PBM"] --> B["Fast Ingestion (pdfimages P4 PBM / pdftoppm)"]
    B --> C["Parallel Pages (rayon): Gray -> Sauvola/Otsu -> Deskew"]
    C --> D["Per-Staff Adaptive Line Tracking + Removal"]
    D --> E["System / Brace / Barline / Measure Segmentation"]
    E --> F["Parallel Measure Symbol Recognition (rayon)"]
    F --> G["Inline Clef / Key / Time + Pitch State Machine"]
    G --> H["Exact-Rational Voice & Measure Closure Solver"]
    H --> I["Canonical Part Ordering + MusicXML 4.0 (.xml / .mxl)"]
    I --> J["Built-in Benchmark & Diff vs Audiveris MXL"]
```

### Key Architectural Decisions

1. **Zero-overhead PDF ingestion (`src/pdf.rs`)**
   - Probes pages with `pdfimages -list`. When pages are 1-bit CCITT Group 4 scans (typical IMSLP/Dover PDFs), extracts raw packed P4 `.pbm` bitmaps directly (~0.2 s for 2 pages at 600 DPI — 2–5× faster than PNG decoding and 9× faster than `pdftoppm -png`).
   - Automatically falls back to `pdftoppm -gray -r 300` for vector, mixed, or grayscale/color PDFs.
   - Downsamples 600 DPI 1-bit scans 2×2 to a clean 300 DPI working grid (`2600×3550`, ~13 px string interline, ~18 px piano interline), preserving hairline staff lines via ink-sensitive thresholding.

2. **Adaptive binarization & curvature-aware deskew (`src/image.rs`)**
   - Already-binary P4 inputs bypass thresholding entirely.
   - Grayscale inputs use fast **integral-image Sauvola adaptive thresholding** (O(W·H), SIMD-friendly linear scans) with Otsu fallback for bimodal pages.
   - **Coarse-to-fine projection-variance skew estimation** detects page rotation to ±0.02° and deskews via fast row-major sampling.

3. **Per-staff interline tracking & staff-line removal (`src/staff.rs`)**
   - Crucial insight from Schubert D.667: string staves use ~26 px interline (600 DPI) while piano staves use ~36.5 px interline (1.4× larger!) within the *same* system.
   - Uses **piecewise horizontal strip tracking** so each staff line records its exact `y(x)` curve (robust to slight residual skew and Dover book-spine curvature) and its own `interline` spacing `sp` and `line_thickness`.
   - Detects curly **piano grand-staff braces `{`** on the left margin via convexity + span analysis (independent of staff scale!).
   - Removes staff lines using vertical-run protection: pixels that participate in vertical strokes longer than `0.5 * sp` (stems, notehead interiors, barlines, accidentals, clefs, slurs) are preserved intact.

4. **System, barline, and measure segmentation (`src/segment.rs`)**
   - Clusters consecutive staves into systems using vertical inter-staff gap ratios.
   - Handles indented first systems by finding each system's own left/right ink envelope rather than assuming a page-wide margin.
   - Detects full-height vertical barlines across all staves (distinguishing single, double, and final barlines) with continuity across grand staves and gaps between string/piano parts.

5. **Parallel symbol recognition (`src/symbols.rs`)**
   - Dispatches every `(page, system, staff, measure)` cell across all CPU cores with `rayon`.
   - Recognizes in normalized interline units (`sp`):
     - **Clefs** (`G2`, `F4`, `C3`, `C4`), including **small inline mid-measure clef changes** (like Piano LH m.1 treble clef right after `3/4`).
     - **Key signatures** (leading and mid-score after double barlines, separating cancel naturals from target sharps/flats -> clean `fifths: i8`).
     - **Time signatures** (top/bottom digit zoning: `2/4`, `3/4`, `4/4`, `6/8`, `3/8`, `C`, cut-`C`).
     - **Stems & beams** (vertical runs + slanted beam bands sampled left/right of each stem tip to preserve broken/partial 16th & 32nd beams).
     - **Noteheads** (filled vs hollow half/whole, separated vertically to retain **chords and octave doublings**; ledger-line aware pitch computation).
     - **Flags, augmentation dots, accidentals (`#`, `b`, `♮`), rests (whole/half/quarter/8th/16th/32nd), trills (`tr`), dynamics (`p`, `f`, `fp`, `sf`, `pp`, `mf`, `mp`, `ff`), hairpins (`<`, `>`), slurs/ties, staccato dots, accents (`>`), and triplet digits (`3`).**

6. **Exact-rational metric & voice solver (`src/rhythm.rs`)**
   - Tracks running `(clef, key_fifths)` state across measures and pages (including mid-measure clef switches!).
   - Assigns simultaneous noteheads sharing a stem to chord tones; separates opposing stem-up / stem-down layers into independent voices.
   - Uses `divisions = 48` (exact integer ticks for 64th, dotted-32nd, 32nd, dotted-16th, triplet-8th, triplet-16th, triplet-32nd).
   - Enforces the strict invariant `sum(voice durations) == measure_duration` via tuplet detection, rest filling for short voices, and minimum-cost duration snapping for excess voices.
   - Assigns canonical chamber/orchestral instrument names and ordering (`Violin`, `Viola`, `Violoncello`, `Double Bass`, `Piano` with 2 staves) from brace topology and clef profiles.

7. **MusicXML 4.0 export & benchmarking (`src/musicxml.rs`, `src/benchmark.rs`)**
   - Emits valid MusicXML `4.0.3` (`score-partwise`) as uncompressed `.musicxml` and compressed `.mxl` ZIP (`META-INF/container.xml`).
   - Built-in `--benchmark-against` compares `faster-audiveris` output directly against Audiveris 5.11.0 `.mxl` (wall time, speedup, stage breakdown, parts, measures, staves, measure-duration validity %, voice-excess count, symbols).

## 3. Roadmap — v0.3 & Beyond (ML-Backed Engine)

Completed in **v0.2.0** (classical CPU engine):
- Top-edge `step_y=1` deskew eliminating Moiré aliasing (`-0.150°..-0.350°` across D.667 p.17–26).
- 5-strip staff detection with single-peak-per-strip consensus, best-window scoring, missing interior line interpolation, center-out parallel tracking (**200/200 staves** on p.17–26), and monotonic DP `staff_slots` alignment.
- Beam-zone & merged double-beam exclusion, canonical-side + harmonic-second noteheads, tilted/upright ellipse matching, dot dedup/staff-line filtering, italic `tr` calibration, opening-header inline `G2` clef detection (catching **Piano LH m.1 `B+T*`**).
- Exact-duration DP quantization (`0` duration/type mismatches), legal rest decomposition, multi-level beaming (`number="1..3"` + hooks), mid-measure inline clef placement, closed hairpin wedges (`0` unclosed wedges), paired `<tuplet>` notations, and `scripts/eval_omr.py` against MusicNet 1727 (`0.672` exact-MIDI F1, `0.706` pitch-class F1, `0.239 s` / `280.1×` speedup vs Audiveris).

**v0.3 — High-accuracy ML glyph & symbol classifier (ONNX / `ort` + optional GPU `wgpu`):**
- Train a compact CNN/CRNN patch classifier on MUSCIMA++ / DeepScoresV2 / OpenOMR / synthetic LilyPond+MuseScore fonts (rendered with Breitkopf-style degradation: skew, ink bleed, 1-bit CCITT noise).
- Run batched GPU inference on the RTX 4060 via `ort` (CUDA/TensorRT EP) or `burn`/`wgpu`, targeting **>0.85 exact-MIDI F1** (surpassing Audiveris `0.724`) on dense romantic piano figuration (16th/32nd runs, cross-staff beams, tuplets, nested voices, chords).

**v0.4 — GPU image kernels (`wgpu`) & full cross-page OCR:**
- Offload Sauvola integral/box filtering, Radon deskew, and morphological distance transforms to `wgpu` compute shaders for large 50–500 page orchestral scores.
- Lightweight OCR (e.g. `ocrs` pure-Rust ONNX text recognition) for printed instrument names, tempo markings (`Andante.`, `Allegro`), and rehearsal letters.
- Global measure-number reconciliation across page turns, multi-measure rests, and repeats/voltas.

**v0.5 — Expanded multi-corpus evaluation harness:**
- Extend `scripts/eval_omr.py` across `musicnet_1727..1730`, Beethoven quartets, and Bach keyboard scores.

## 4. Verification Criteria

- `cargo test` passes unit tests covering binarization, deskew, staff tracking, barline detection, clef/key/accidental/notehead recognition, exact-rational voice closure, and MusicXML 4.0 round-trip validity.
- `cargo build --release` builds cleanly with zero errors.
- Running `faster-audiveris` on pages 17–18 of `IMSLP262744` produces valid `.musicxml` and `.mxl` with:
  - Measured wall time and speedup vs Audiveris 5.11.0 (67 s).
  - Exact system (8), staff (40), and measure (32) counts.
  - 100.0% measure-duration validity (`0` excess errors).
  - Honest accuracy comparison noting what works accurately and where Phase 2 ML glyph recognition is still needed.
