#!/usr/bin/env python3
"""Evaluate MusicXML/MXL output against Audiveris baseline and MusicNet CSV ground truth."""

import argparse
import csv
import json
import sys
import xml.etree.ElementTree as ET
import zipfile
from collections import Counter

NOTE_PC = {"C": 0, "D": 2, "E": 4, "F": 5, "G": 7, "A": 9, "B": 11}
TYPE_TICKS = {
    "whole": 4.0,
    "half": 2.0,
    "quarter": 1.0,
    "eighth": 0.5,
    "16th": 0.25,
    "32nd": 0.125,
    "64th": 0.0625,
}
DEFAULT_INST_MAP = {"41": 0, "42": 1, "43": 2, "1": 3}


def load_xml_root(path: str) -> ET.Element:
    if path.lower().endswith(".mxl"):
        with zipfile.ZipFile(path) as z:
            name = next(
                n for n in z.namelist() if n.endswith(".xml") and not n.startswith("META-INF/")
            )
            return ET.fromstring(z.read(name))
    return ET.parse(path).getroot()


def conformance_metrics(root: ET.Element) -> dict:
    valid_m = 0
    invalid_m = 0
    mismatches = 0
    unclosed_wedges = 0
    notes = 0
    chords = 0
    rests = 0
    beams = 0
    sec_beams = 0
    dots = 0
    trills = 0
    clefs = 0

    for part in root.findall("part"):
        div = 1
        beats, beat_type = 4, 4
        open_wedges = 0
        for m in part.findall("measure"):
            attrs = m.findall("attributes")
            for a in attrs:
                d = a.findtext("divisions")
                if d:
                    div = int(d)
                b = a.findtext("time/beats")
                bt = a.findtext("time/beat-type")
                if b and bt:
                    beats, beat_type = int(b), int(bt)
                clefs += len(a.findall("clef"))
            expected = div * 4 * beats // beat_type
            cursor = 0
            max_cursor = 0
            voice_end = {}
            for child in m:
                if child.tag == "backup":
                    cursor -= int(child.findtext("duration", "0"))
                elif child.tag == "forward":
                    cursor += int(child.findtext("duration", "0"))
                    max_cursor = max(max_cursor, cursor)
                elif child.tag == "direction":
                    for w in child.findall("direction-type/wedge"):
                        wt = w.attrib.get("type")
                        if wt in ("crescendo", "diminuendo"):
                            open_wedges += 1
                        elif wt == "stop":
                            open_wedges = max(0, open_wedges - 1)
                elif child.tag == "note":
                    is_chord = child.find("chord") is not None
                    is_grace = child.find("grace") is not None
                    is_rest = child.find("rest") is not None
                    wm_rest = is_rest and child.find("rest").attrib.get("measure") == "yes"
                    dur = int(child.findtext("duration", "0"))
                    v = child.findtext("voice", "1")
                    nt = child.findtext("type")
                    nd = len(child.findall("dot"))
                    dots += nd
                    trills += len(child.findall("notations/ornaments/trill-mark"))
                    for bm in child.findall("beam"):
                        beams += 1
                        if int(bm.attrib.get("number", "1")) >= 2:
                            sec_beams += 1
                    if is_chord:
                        chords += 1
                    if is_rest:
                        rests += 1
                    else:
                        notes += 1
                    if not is_grace and not wm_rest and nt in TYPE_TICKS:
                        exp = TYPE_TICKS[nt] * div
                        if nd == 1:
                            exp *= 1.5
                        elif nd == 2:
                            exp *= 1.75
                        tm = child.find("time-modification")
                        if tm is not None:
                            act = int(tm.findtext("actual-notes", "1"))
                            norm = int(tm.findtext("normal-notes", "1"))
                            exp = exp * norm / act
                        if round(exp) != dur:
                            mismatches += 1
                    if not is_chord and not is_grace:
                        cursor += dur
                        voice_end[v] = max(voice_end.get(v, 0), cursor)
                        max_cursor = max(max_cursor, cursor)
            if voice_end and all(ve == expected for ve in voice_end.values()) and max_cursor == expected:
                valid_m += 1
            else:
                invalid_m += 1
        unclosed_wedges += open_wedges

    total_m = valid_m + invalid_m
    return {
        "valid_measures": valid_m,
        "total_measures": total_m,
        "validity_pct": round(100.0 * valid_m / max(total_m, 1), 2),
        "duration_type_mismatches": mismatches,
        "unclosed_wedges": unclosed_wedges,
        "notes": notes,
        "chords": chords,
        "rests": rests,
        "beams": beams,
        "secondary_beams": sec_beams,
        "dots": dots,
        "trills": trills,
        "clefs": clefs,
    }


def extract_midi_by_measure(root: ET.Element) -> dict:
    res = {}
    for pi, part in enumerate(root.findall("part")):
        for m in part.findall("measure"):
            mn = int(m.attrib["number"])
            c = Counter()
            for n in m.findall("note"):
                p = n.find("pitch")
                if p is not None:
                    midi = (
                        (int(p.findtext("octave")) + 1) * 12
                        + NOTE_PC[p.findtext("step")]
                        + int(p.findtext("alter", "0"))
                    )
                    c[midi] += 1
            res[(pi, mn)] = c
    return res


def load_musicnet_gt(csv_path: str, start_beat_offset: float, beats_per_measure: float, max_measure: int) -> dict:
    gt = {}
    with open(csv_path, newline="") as f:
        for r in csv.DictReader(f):
            pi = DEFAULT_INST_MAP.get(r["instrument"])
            if pi is None:
                continue
            mnum = int((float(r["start_beat"]) - start_beat_offset) // beats_per_measure) + 1
            if 1 <= mnum <= max_measure:
                gt.setdefault((pi, mnum), Counter())[int(r["note"])] += 1
    return gt


def prf1(pred: dict, ref: dict, max_measure: int, pitch_class: bool = False) -> dict:
    tp = fp = fn = 0
    per_part = {}
    for pi in range(4):
        ptp = pfp = pfn = 0
        for mn in range(1, max_measure + 1):
            oc = pred.get((pi, mn), Counter())
            ac = ref.get((pi, mn), Counter())
            if pitch_class:
                oc_t, ac_t = Counter(), Counter()
                for k, v in oc.items():
                    oc_t[k % 12] += v
                for k, v in ac.items():
                    ac_t[k % 12] += v
                oc, ac = oc_t, ac_t
            for k in set(oc) | set(ac):
                m = min(oc[k], ac[k])
                ptp += m
                pfp += max(0, oc[k] - ac[k])
                pfn += max(0, ac[k] - oc[k])
        pp = ptp / max(ptp + pfp, 1)
        pr = ptp / max(ptp + pfn, 1)
        per_part[f"P{pi + 1}"] = {
            "tp": ptp,
            "fp": pfp,
            "fn": pfn,
            "precision": round(pp, 4),
            "recall": round(pr, 4),
            "f1": round(2 * pp * pr / max(pp + pr, 1e-9), 4),
        }
        tp += ptp
        fp += pfp
        fn += pfn
    p = tp / max(tp + fp, 1)
    r = tp / max(tp + fn, 1)
    return {
        "tp": tp,
        "fp": fp,
        "fn": fn,
        "precision": round(p, 4),
        "recall": round(r, 4),
        "f1": round(2 * p * r / max(p + r, 1e-9), 4),
        "per_part": per_part,
    }


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("score", help="Path to .musicxml or .mxl to evaluate")
    ap.add_argument("--baseline", help="Optional Audiveris .mxl baseline")
    ap.add_argument("--musicnet-csv", help="Optional MusicNet CSV ground-truth labels")
    ap.add_argument("--start-beat-offset", type=float, default=4.0)
    ap.add_argument("--beats-per-measure", type=float, default=3.0)
    ap.add_argument("--measures", type=int, default=32)
    ap.add_argument("--json", action="store_true", help="Print JSON output")
    args = ap.parse_args()

    root = load_xml_root(args.score)
    report = {"score": args.score, "conformance": conformance_metrics(root)}
    pred_midi = extract_midi_by_measure(root)

    if args.baseline:
        base_root = load_xml_root(args.baseline)
        report["vs_baseline_midi"] = prf1(pred_midi, extract_midi_by_measure(base_root), args.measures)
    if args.musicnet_csv:
        gt = load_musicnet_gt(args.musicnet_csv, args.start_beat_offset, args.beats_per_measure, args.measures)
        report["vs_musicnet_midi"] = prf1(pred_midi, gt, args.measures, pitch_class=False)
        report["vs_musicnet_pitch_class"] = prf1(pred_midi, gt, args.measures, pitch_class=True)

    if args.json:
        print(json.dumps(report, indent=2))
        return 0

    c = report["conformance"]
    print(f"Score: {args.score}")
    print(
        f"  Conformance: {c['valid_measures']}/{c['total_measures']} ({c['validity_pct']:.1f}%) valid, "
        f"{c['duration_type_mismatches']} dur/type mismatches, {c['unclosed_wedges']} unclosed wedges"
    )
    print(
        f"  Symbols: {c['notes']} notes ({c['chords']} chords), {c['rests']} rests, "
        f"{c['beams']} beams ({c['secondary_beams']} sec+), {c['dots']} dots, {c['trills']} trills, {c['clefs']} clefs"
    )
    for key, label in [
        ("vs_baseline_midi", "vs Baseline (exact MIDI)"),
        ("vs_musicnet_midi", "vs MusicNet (exact MIDI)"),
        ("vs_musicnet_pitch_class", "vs MusicNet (pitch class)"),
    ]:
        if key in report:
            m = report[key]
            print(
                f"  {label}: P={m['precision']:.3f} R={m['recall']:.3f} F1={m['f1']:.3f} "
                f"(TP={m['tp']} FP={m['fp']} FN={m['fn']})"
            )
            if key != "vs_musicnet_pitch_class":
                parts = " ".join(f"{pk}:{pv['f1']:.3f}" for pk, pv in m["per_part"].items())
                print(f"    Per-part F1: {parts}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
