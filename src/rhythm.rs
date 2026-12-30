use crate::types::{
    BarlineKind, ClefKind, DynamicKind, KeySignature, MarkingKind, NoteType, Part,
    Pitch, RawMeasureContent, RawNotehead, RawRest, SolvedMeasure, SolvedNote, SolvedVoice,
    StemDir, SymbolStats, TimeSignature, WedgeKind,
};
use std::collections::HashMap;

pub const DEFAULT_DIVISIONS: i32 = 48;

#[derive(Debug, Clone)]
pub struct LogicalPartDef {
    pub id: String,
    pub name: String,
    pub abbreviation: String,
    /// Indices into a system's staff array (len 1 for single staff, len 2 for grand-staff piano).
    pub staff_indices: Vec<usize>,
}

/// Groups system staves into canonical logical parts (handling piano grand-staff braces)
/// using brace voting and majority clef profiles across all systems.
pub fn infer_logical_parts(
    staff_count: usize,
    brace_votes: &[usize],
    all_raw: &[RawMeasureContent],
) -> Vec<LogicalPartDef> {
    if staff_count == 0 {
        return Vec::new();
    }

    // Majority clef per staff index across system starts.
    let mut majority_clefs: Vec<ClefKind> = vec![ClefKind::Treble; staff_count];
    for s in 0..staff_count {
        let mut counts: [usize; 4] = [0; 4];
        for m in all_raw.iter().filter(|m| m.staff_in_system == s && m.measure_in_system == 0) {
            if let Some(first) = m.clefs.first() {
                match first.clef {
                    ClefKind::Treble => counts[0] += 1,
                    ClefKind::Bass => counts[1] += 1,
                    ClefKind::Alto => counts[2] += 1,
                    ClefKind::Tenor => counts[3] += 1,
                }
            }
        }
        let (best_idx, _) = counts
            .iter()
            .enumerate()
            .max_by_key(|&(_, c)| c)
            .unwrap_or((0, &0));
        majority_clefs[s] = match best_idx {
            0 => ClefKind::Treble,
            1 => ClefKind::Bass,
            2 => ClefKind::Alto,
            _ => ClefKind::Tenor,
        };
    }

    // Group adjacent staves joined by a piano curly brace.
    let total_systems = all_raw
        .iter()
        .map(|m| (m.page_index, m.system_index))
        .collect::<std::collections::HashSet<_>>()
        .len()
        .max(1);

    let mut groups: Vec<(Vec<usize>, bool)> = Vec::new();
    let mut i = 0;
    while i < staff_count {
        let has_brace = brace_votes.get(i).copied().unwrap_or(0) * 2 >= total_systems;
        if has_brace && i + 1 < staff_count {
            groups.push((vec![i, i + 1], true));
            i += 2;
        } else {
            groups.push((vec![i], false));
            i += 1;
        }
    }

    // Canonical chamber / orchestral naming & part metadata.
    let non_piano_count = groups.iter().filter(|(_, p)| !*p).count();
    let mut bass_seen = 0usize;
    let mut treble_seen = 0usize;
    let mut parts = Vec::with_capacity(groups.len());

    for (idx, (st_idxs, is_piano)) in groups.into_iter().enumerate() {
        let (name, abbr) = if is_piano {
            ("Piano".to_string(), "Pno.".to_string())
        } else {
            let clef = majority_clefs[st_idxs[0]];
            match (non_piano_count, idx, clef) {
                (3, 0, _) => ("Violin".to_string(), "Vln.".to_string()),
                (3, 1, _) => ("Viola".to_string(), "Vla.".to_string()),
                (3, 2, _) => ("Violoncello".to_string(), "Vc.".to_string()),
                (4, 0, ClefKind::Treble) => {
                    if majority_clefs.get(1) == Some(&ClefKind::Treble) {
                        ("Violin I".to_string(), "Vln. I".to_string())
                    } else {
                        ("Violin".to_string(), "Vln.".to_string())
                    }
                }
                (4, 1, ClefKind::Treble) => ("Violin II".to_string(), "Vln. II".to_string()),
                (4, _, ClefKind::Alto) => ("Viola".to_string(), "Vla.".to_string()),
                (4, _, ClefKind::Bass) => {
                    bass_seen += 1;
                    if bass_seen == 1 {
                        ("Violoncello".to_string(), "Vc.".to_string())
                    } else {
                        ("Double Bass".to_string(), "Db.".to_string())
                    }
                }
                (_, _, ClefKind::Treble) => {
                    treble_seen += 1;
                    if treble_seen == 1 {
                        ("Violin".to_string(), "Vln.".to_string())
                    } else {
                        (format!("Violin {treble_seen}"), format!("Vln. {treble_seen}"))
                    }
                }
                (_, _, ClefKind::Alto) => ("Viola".to_string(), "Vla.".to_string()),
                (_, _, ClefKind::Tenor) => ("Violoncello".to_string(), "Vc.".to_string()),
                (_, _, ClefKind::Bass) => {
                    bass_seen += 1;
                    if bass_seen == 1 {
                        ("Violoncello".to_string(), "Vc.".to_string())
                    } else {
                        ("Double Bass".to_string(), "Db.".to_string())
                    }
                }
            }
        };

        parts.push(LogicalPartDef {
            id: format!("P{}", idx + 1),
            name,
            abbreviation: abbr,
            staff_indices: st_idxs,
        });
    }

    parts
}

/// Solves raw per-staff measures into strictly closed, rhythmically valid MusicXML-ready Parts.
pub fn solve_score(
    part_defs: &[LogicalPartDef],
    raw_measures: &[RawMeasureContent],
    total_measures: usize,
    stats: &mut SymbolStats,
) -> Vec<Part> {
    let divisions = DEFAULT_DIVISIONS;

    // Infer global initial time signature from measure 0 across all staves (mode).
    let mut ts_counts: HashMap<(u8, u8), usize> = HashMap::new();
    for m in raw_measures.iter().filter(|m| m.global_measure == 1) {
        if let Some(ts) = m.time_sig {
            *ts_counts.entry((ts.beats, ts.beat_type)).or_insert(0) += 1;
        }
    }
    let initial_ts = ts_counts
        .into_iter()
        .max_by_key(|&(_, c)| c)
        .map(|((b, bt), _)| TimeSignature { beats: b, beat_type: bt })
        .unwrap_or(TimeSignature { beats: 3, beat_type: 4 });

    // Infer global initial key signature from measure 0 (mode).
    let mut key_counts: HashMap<i8, usize> = HashMap::new();
    for m in raw_measures.iter().filter(|m| m.global_measure == 1) {
        if let Some(ks) = m.key_sig {
            *key_counts.entry(ks.fifths).or_insert(0) += 1;
        }
    }
    let initial_key = key_counts
        .into_iter()
        .max_by_key(|&(_, c)| c)
        .map(|(f, _)| f)
        .unwrap_or(0);

    // Index raw measures by (global_measure, staff_in_system).
    let mut lookup: HashMap<(usize, usize), &RawMeasureContent> = HashMap::new();
    for m in raw_measures {
        lookup.insert((m.global_measure, m.staff_in_system), m);
    }

    let mut parts_out = Vec::with_capacity(part_defs.len());

    for pdef in part_defs {
        let n_staves = pdef.staff_indices.len();
        let mut active_clefs: Vec<ClefKind> = pdef
            .staff_indices
            .iter()
            .enumerate()
            .map(|(li, &si)| {
                let mut counts: [usize; 4] = [0; 4];
                for m in raw_measures
                    .iter()
                    .filter(|m| m.staff_in_system == si && m.measure_in_system == 0)
                {
                    if let Some(first) = m.clefs.first() {
                        match first.clef {
                            ClefKind::Treble => counts[0] += 1,
                            ClefKind::Bass => counts[1] += 1,
                            ClefKind::Alto => counts[2] += 1,
                            ClefKind::Tenor => counts[3] += 1,
                        }
                    }
                }
                let total: usize = counts.iter().sum();
                if total == 0 {
                    if n_staves == 2 && li == 1 {
                        ClefKind::Bass
                    } else {
                        ClefKind::Treble
                    }
                } else {
                    match counts.iter().enumerate().max_by_key(|&(_, c)| c).unwrap().0 {
                        0 => ClefKind::Treble,
                        1 => ClefKind::Bass,
                        2 => ClefKind::Alto,
                        _ => ClefKind::Tenor,
                    }
                }
            })
            .collect();
        let mut active_key = initial_key;
        let mut active_ts = initial_ts;
        let mut solved_measures = Vec::with_capacity(total_measures);

        for gm in 1..=total_measures {
            let mut m_clefs_emit: Vec<(u8, ClefKind, bool)> = Vec::new();
            let mut emit_key: Option<i8> = None;
            let mut emit_ts: Option<TimeSignature> = None;
            let mut barline_after = BarlineKind::Regular;
            let mut voices: Vec<SolvedVoice> = Vec::new();
            let mut dynamics: Vec<(u8, DynamicKind)> = Vec::new();
            let mut wedges: Vec<(u8, WedgeKind)> = Vec::new();
            let mut trills_count = 0usize;
            let mut slurs_count = 0usize;
            let mut was_repaired = false;

            if gm == 1 {
                emit_key = Some(active_key);
                emit_ts = Some(active_ts);
                for (li, &c) in active_clefs.iter().enumerate() {
                    m_clefs_emit.push(((li + 1) as u8, c, false));
                }
            }

            // Detect key change across system starts (majority vote across all staves in measure gm).
            if gm > 1 {
                let mut kc: HashMap<i8, usize> = HashMap::new();
                for m in raw_measures.iter().filter(|m| m.global_measure == gm && m.measure_in_system == 0) {
                    if let Some(KeySignature { fifths, .. }) = m.key_sig {
                        *kc.entry(fifths).or_insert(0) += 1;
                    }
                }
                if let Some((best_f, cnt)) = kc.into_iter().max_by_key(|&(_, c)| c) {
                    if cnt >= 2 && best_f != active_key {
                        active_key = best_f;
                        emit_key = Some(best_f);
                        stats.key_changes += 1;
                    }
                }
            }

            let expected_ticks = active_ts.measure_ticks(divisions);

            for (local_idx, &global_staff_idx) in pdef.staff_indices.iter().enumerate() {
                let staff_num = (local_idx + 1) as u8;
                let voice_base = if n_staves == 2 && local_idx == 1 { 5u8 } else { 1u8 };

                let Some(raw) = lookup.get(&(gm, global_staff_idx)) else {
                    voices.push(empty_measure_voice(staff_num, voice_base, expected_ticks, divisions));
                    continue;
                };
                if raw.barline_after != BarlineKind::Regular {
                    barline_after = raw.barline_after;
                }

                // Track clefs (including mid-measure inline clef changes!).
                let start_clef = active_clefs[local_idx];
                let mut clef_timeline: Vec<(i32, ClefKind)> = vec![(i32::MIN, start_clef)];
                for cc in &raw.clefs {
                    stats.clefs_detected += 1;
                    if cc.is_cue || (raw.measure_in_system == 0 && cc.x > raw.x0 + 80) {
                        if cc.clef != *clef_timeline.last().map(|(_, c)| c).unwrap_or(&start_clef) {
                            clef_timeline.push((cc.x, cc.clef));
                            m_clefs_emit.push((staff_num, cc.clef, true));
                            stats.inline_clefs += 1;
                        }
                    } else if gm > 1 && cc.clef != start_clef {
                        // Leading clef change at start of a new system
                        clef_timeline = vec![(i32::MIN, cc.clef)];
                        m_clefs_emit.push((staff_num, cc.clef, false));
                    }
                }
                active_clefs[local_idx] = clef_timeline.last().map(|(_, c)| *c).unwrap_or(start_clef);

                // Collect markings & tuplet flag.
                let mut has_tuplet_three = false;
                let mut trill_xs: Vec<f32> = Vec::new();
                let mut slur_spans: Vec<(f32, f32)> = Vec::new();
                for mk in &raw.markings {
                    match mk.kind {
                        MarkingKind::Trill => {
                            trills_count += 1;
                            stats.trills += 1;
                            trill_xs.push(mk.x);
                        }
                        MarkingKind::Dynamic(d) => {
                            dynamics.push((staff_num, d));
                            stats.dynamics += 1;
                        }
                        MarkingKind::Wedge(w) => {
                            wedges.push((staff_num, w));
                            stats.wedges += 1;
                        }
                        MarkingKind::Slur => {
                            slurs_count += 1;
                            stats.slurs += 1;
                            slur_spans.push((mk.x, mk.end_x));
                        }
                        MarkingKind::Tie => {}
                        MarkingKind::TupletThree => {
                            has_tuplet_three = true;
                            stats.tuplets += 1;
                        }
                    }
                }

                // Solve noteheads & rests into 1 or 2 voices (stem-up vs stem-down overlap).
                let (mut st_voices, repaired) = solve_staff_measure(
                    &raw.noteheads,
                    &raw.rests,
                    &clef_timeline,
                    active_key,
                    staff_num,
                    voice_base,
                    expected_ticks,
                    divisions,
                    has_tuplet_three,
                    &trill_xs,
                    &slur_spans,
                    stats,
                );
                if repaired {
                    was_repaired = true;
                    stats.repaired_measures += 1;
                }
                voices.append(&mut st_voices);
            }

            solved_measures.push(SolvedMeasure {
                number: gm,
                divisions: if gm == 1 { Some(divisions) } else { None },
                key_fifths: emit_key,
                time_sig: emit_ts,
                clefs: m_clefs_emit,
                barline_after,
                voices,
                dynamics,
                wedges,
                trills_count,
                slurs_count,
                expected_ticks,
                was_repaired,
            });
            let _ = &mut active_ts;
        }

        parts_out.push(Part {
            id: pdef.id.clone(),
            name: pdef.name.clone(),
            abbreviation: pdef.abbreviation.clone(),
            staves: n_staves as u8,
            measures: solved_measures,
        });
    }

    parts_out
}

#[derive(Debug, Clone)]
enum RawEvent {
    Chord {
        x: f32,
        stem_dir: StemDir,
        raw_ticks: i64,
        beam_count: u8,
        heads: Vec<RawNotehead>,
    },
    Rest {
        x: f32,
        raw_ticks: i64,
        is_whole_measure: bool,
    },
}

impl RawEvent {
    fn x(&self) -> f32 {
        match self {
            RawEvent::Chord { x, .. } => *x,
            RawEvent::Rest { x, .. } => *x,
        }
    }
    fn ticks(&self) -> i64 {
        match self {
            RawEvent::Chord { raw_ticks, .. } => *raw_ticks,
            RawEvent::Rest { raw_ticks, .. } => *raw_ticks,
        }
    }
    fn set_ticks(&mut self, t: i64) {
        match self {
            RawEvent::Chord { raw_ticks, .. } => *raw_ticks = t,
            RawEvent::Rest { raw_ticks, .. } => *raw_ticks = t,
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn solve_staff_measure(
    noteheads: &[RawNotehead],
    rests: &[RawRest],
    clef_timeline: &[(i32, ClefKind)],
    key_fifths: i8,
    staff_num: u8,
    voice_base: u8,
    expected_ticks: i64,
    divisions: i32,
    has_tuplet_three: bool,
    trill_xs: &[f32],
    slur_spans: &[(f32, f32)],
    stats: &mut SymbolStats,
) -> (Vec<SolvedVoice>, bool) {
    // Cluster noteheads sharing a stem (same `stem_x` within 2 px) into Chord events!
    // Unstemmed whole notes become individual chords.
    let mut chords: Vec<RawEvent> = Vec::new();
    let mut sorted_heads = noteheads.to_vec();
    sorted_heads.sort_by(|a, b| a.x.total_cmp(&b.x).then_with(|| a.y.total_cmp(&b.y)));

    for h in sorted_heads {
        stats.noteheads += 1;
        if h.accidental.is_some() {
            stats.accidentals += 1;
        }
        stats.dots += h.dots as usize;
        if h.has_staccato || h.has_accent {
            stats.articulations += 1;
        }
        if h.beam_count > 0 {
            stats.beams += 1;
        }

        let key_x = h.stem_x.unwrap_or(h.x);
        let merged = if h.whole_like {
            None
        } else {
            chords.iter_mut().find(|ev| match ev {
                RawEvent::Chord { x, stem_dir, .. } => {
                    (*x - key_x).abs() <= 4.0 && *stem_dir == h.stem_dir
                }
                _ => false,
            })
        };

        if let Some(RawEvent::Chord { heads, .. }) = merged {
            // Avoid exact duplicate staff_step in same chord
            if heads.iter().all(|k| k.staff_step != h.staff_step) {
                heads.push(h);
                stats.chords += 1;
            }
        } else {
            let note_type = if h.whole_like {
                NoteType::Whole
            } else if h.hollow {
                NoteType::Half
            } else {
                NoteType::from_beams(h.beam_count.max(h.flag_count))
            };
            let mut ticks = note_type.base_duration().to_ticks(divisions);
            if h.dots == 1 {
                ticks = ticks * 3 / 2;
            } else if h.dots >= 2 {
                ticks = ticks * 7 / 4;
            }
            chords.push(RawEvent::Chord {
                x: key_x,
                stem_dir: h.stem_dir,
                raw_ticks: ticks.max(3),
                beam_count: h.beam_count,
                heads: vec![h],
            });
        }
    }

    // Add rests as events.
    let mut rest_events: Vec<RawEvent> = Vec::new();
    for r in rests {
        stats.rests += 1;
        let ticks = if r.is_whole_measure_candidate && chords.is_empty() {
            expected_ticks
        } else {
            r.note_type.base_duration().to_ticks(divisions)
        };
        rest_events.push(RawEvent::Rest {
            x: r.x,
            raw_ticks: ticks,
            is_whole_measure: r.is_whole_measure_candidate && chords.is_empty(),
        });
    }

    // Separate into Voice 1 & Voice 2 ONLY when both stem-up and stem-down chords are genuinely
    // abundant and interleaved (avoids false voice splits from single-voice stem flips!).
    let up_count = chords
        .iter()
        .filter(|e| matches!(e, RawEvent::Chord { stem_dir: StemDir::Up, .. }))
        .count();
    let down_count = chords
        .iter()
        .filter(|e| matches!(e, RawEvent::Chord { stem_dir: StemDir::Down, .. }))
        .count();
    let two_voices = up_count >= 2
        && down_count >= 2
        && chords.iter().map(|e| e.ticks()).sum::<i64>() > expected_ticks + expected_ticks / 4;

    if two_voices {
        let mut v1_ev: Vec<RawEvent> = Vec::new();
        let mut v2_ev: Vec<RawEvent> = Vec::new();
        for ev in chords {
            match ev {
                RawEvent::Chord { stem_dir: StemDir::Down, .. } => v2_ev.push(ev),
                _ => v1_ev.push(ev),
            }
        }
        for r in rest_events {
            v1_ev.push(r);
        }
        v1_ev.sort_by(|a, b| a.x().total_cmp(&b.x()));
        v2_ev.sort_by(|a, b| a.x().total_cmp(&b.x()));
        let (sv1, r1) = finalize_voice(v1_ev, clef_timeline, key_fifths, staff_num, voice_base, expected_ticks, divisions, has_tuplet_three, trill_xs, slur_spans);
        let (sv2, r2) = finalize_voice(v2_ev, clef_timeline, key_fifths, staff_num, voice_base + 1, expected_ticks, divisions, has_tuplet_three, trill_xs, slur_spans);
        (vec![sv1, sv2], r1 || r2)
    } else {
        let mut all_ev = chords;
        all_ev.extend(rest_events);
        all_ev.sort_by(|a, b| a.x().total_cmp(&b.x()));
        let (sv1, r1) = finalize_voice(all_ev, clef_timeline, key_fifths, staff_num, voice_base, expected_ticks, divisions, has_tuplet_three, trill_xs, slur_spans);
        (vec![sv1], r1)
    }
}

#[allow(clippy::too_many_arguments)]
fn finalize_voice(
    mut events: Vec<RawEvent>,
    clef_timeline: &[(i32, ClefKind)],
    key_fifths: i8,
    staff_num: u8,
    voice_num: u8,
    expected_ticks: i64,
    divisions: i32,
    has_tuplet_three: bool,
    trill_xs: &[f32],
    slur_spans: &[(f32, f32)],
) -> (SolvedVoice, bool) {
    if events.is_empty() {
        return (empty_measure_voice(staff_num, voice_num, expected_ticks, divisions), false);
    }

    let mut repaired = false;
    let raw_sum: i64 = events.iter().map(|e| e.ticks()).sum();

    if raw_sum != expected_ticks {
        // Attempt clean triplet scaling (2/3) if triplet '3' was detected and reduces error drastically.
        if has_tuplet_three {
            let scaled = raw_sum * 2 / 3;
            if (scaled - expected_ticks).abs() < (raw_sum - expected_ticks).abs() {
                for ev in &mut events {
                    ev.set_ticks(((ev.ticks() * 2 + 1) / 3).max(3));
                }
            }
        }
        let cur_sum: i64 = events.iter().map(|e| e.ticks()).sum();
        if cur_sum < expected_ticks {
            let gap = expected_ticks - cur_sum;
            if events.len() == 1 && matches!(events[0], RawEvent::Rest { .. }) {
                events[0].set_ticks(expected_ticks);
            } else {
                // Append explicit rest filling exact deficit
                let last_x = events.last().map(|e| e.x()).unwrap_or(0.0) + 10.0;
                events.push(RawEvent::Rest {
                    x: last_x,
                    raw_ticks: gap,
                    is_whole_measure: false,
                });
            }
            repaired = true;
        } else if cur_sum > expected_ticks {
            // Excess duration: snap/scale events proportionally into strictly positive ticks
            // whose sum equals `expected_ticks` EXACTLY (0 excess bugs guaranteed!).
            let max_events = (expected_ticks / 3).max(1) as usize;
            if events.len() > max_events {
                // Prefer dropping non-chord rests first, then lowest-confidence trailing chords
                events.sort_by_key(|e| match e {
                    RawEvent::Chord { .. } => 0,
                    RawEvent::Rest { .. } => 1,
                });
                events.truncate(max_events);
                events.sort_by(|a, b| a.x().total_cmp(&b.x()));
            }
            let total_before: i64 = events.iter().map(|e| e.ticks()).sum();
            let scale = expected_ticks as f64 / total_before.max(1) as f64;
            let n = events.len();
            let mut allocated = 0i64;
            for (i, ev) in events.iter_mut().enumerate() {
                if i + 1 == n {
                    let rem = (expected_ticks - allocated).max(1);
                    ev.set_ticks(rem);
                } else {
                    let remaining_min = (n - 1 - i) as i64 * 3;
                    let target = ((ev.ticks() as f64 * scale).round() as i64 / 3 * 3).max(3);
                    let clamped = target.min((expected_ticks - allocated - remaining_min).max(1));
                    ev.set_ticks(clamped);
                    allocated += clamped;
                }
            }
            repaired = true;
        }
    }

    // Resolve final pitches using active clef timeline + key signature + measure-local accidental memory!
    let ks = KeySignature {
        fifths: key_fifths,
        canceled_naturals: 0,
    };
    let mut accidental_state: HashMap<i32, i8> = HashMap::new(); // diatonic -> active alter
    let mut notes_out: Vec<SolvedNote> = Vec::new();
    let total_evs = events.len();

    for (idx, ev) in events.into_iter().enumerate() {
        match ev {
            RawEvent::Rest {
                x,
                raw_ticks,
                is_whole_measure,
                ..
            } => {
                let (nt, dots) = NoteType::from_ticks(raw_ticks, divisions);
                notes_out.push(SolvedNote {
                    pitch: None,
                    duration_ticks: raw_ticks,
                    note_type: if is_whole_measure { NoteType::Whole } else { nt },
                    dots: if is_whole_measure { 0 } else { dots },
                    is_chord_member: false,
                    is_whole_measure_rest: is_whole_measure,
                    staff: staff_num,
                    voice: voice_num,
                    stem_dir: StemDir::None,
                    accidental: None,
                    beam_begin: false,
                    beam_continue: false,
                    beam_end: false,
                    beam_level: 0,
                    tie_start: false,
                    tie_stop: false,
                    slur_start: false,
                    slur_stop: false,
                    trill: false,
                    staccato: false,
                    accent: false,
                    tuplet_actual: None,
                    tuplet_normal: None,
                    x,
                });
            }
            RawEvent::Chord {
                x,
                stem_dir,
                raw_ticks,
                beam_count,
                mut heads,
                ..
            } => {
                // Find active clef at this chord's horizontal coordinate (respects mid-measure clef changes!).
                let active_clef = clef_timeline
                    .iter()
                    .rev()
                    .find(|&&(cx, _)| cx <= x.round() as i32)
                    .map(|&(_, c)| c)
                    .unwrap_or(ClefKind::Treble);

                // Sort chord tones lowest-to-highest pitch
                heads.sort_by_key(|h| h.staff_step);
                let (nt, dots) = NoteType::from_ticks(raw_ticks, divisions);
                let has_trill = trill_xs.iter().any(|&tx| (tx - x).abs() <= 22.0);
                let _ = (idx, total_evs);

                for (hi, h) in heads.into_iter().enumerate() {
                    let diatonic = active_clef.staff_step_to_diatonic(h.staff_step);
                    let step_class = diatonic.rem_euclid(7) as usize;
                    let alter = if let Some(acc) = h.accidental {
                        let a = acc.alter();
                        accidental_state.insert(diatonic, a);
                        a
                    } else if let Some(&mem_a) = accidental_state.get(&diatonic) {
                        mem_a
                    } else {
                        ks.alter_for_step(step_class)
                    };
                    let pitch = Pitch::from_diatonic(diatonic, alter);

                    notes_out.push(SolvedNote {
                        pitch: Some(pitch),
                        duration_ticks: raw_ticks,
                        note_type: nt,
                        dots,
                        is_chord_member: hi > 0,
                        is_whole_measure_rest: false,
                        staff: staff_num,
                        voice: voice_num,
                        stem_dir,
                        accidental: h.accidental,
                        beam_begin: false,
                        beam_continue: false,
                        beam_end: false,
                        beam_level: beam_count,
                        tie_start: false,
                        tie_stop: false,
                        slur_start: false,
                        slur_stop: false,
                        trill: hi == 0 && has_trill,
                        staccato: hi == 0 && h.has_staccato,
                        accent: hi == 0 && h.has_accent,
                        tuplet_actual: if has_tuplet_three && beam_count >= 1 { Some(3) } else { None },
                        tuplet_normal: if has_tuplet_three && beam_count >= 1 { Some(2) } else { None },
                        x,
                    });
                }
            }
        }
    }

    // Assign beam begin/continue/end runs on non-chord-member notes with beam_level >= 1.
    assign_beam_groups(&mut notes_out);

    // Attach slur start/stop markers to the primary note nearest each slur span's endpoints.
    for &(sx0, sx1) in slur_spans {
        let start_idx = notes_out
            .iter()
            .enumerate()
            .filter(|(_, n)| !n.is_chord_member && n.pitch.is_some())
            .min_by(|(_, a), (_, b)| (a.x - sx0).abs().total_cmp(&(b.x - sx0).abs()))
            .map(|(i, _)| i);
        let end_idx = notes_out
            .iter()
            .enumerate()
            .filter(|(_, n)| !n.is_chord_member && n.pitch.is_some())
            .min_by(|(_, a), (_, b)| (a.x - sx1).abs().total_cmp(&(b.x - sx1).abs()))
            .map(|(i, _)| i);
        if let (Some(si), Some(ei)) = (start_idx, end_idx) {
            if ei > si {
                notes_out[si].slur_start = true;
                notes_out[ei].slur_stop = true;
            }
        }
    }

    (
        SolvedVoice {
            staff: staff_num,
            voice: voice_num,
            notes: notes_out,
        },
        repaired,
    )
}

fn assign_beam_groups(notes: &mut [SolvedNote]) {
    let primary_indices: Vec<usize> = notes
        .iter()
        .enumerate()
        .filter(|(_, n)| !n.is_chord_member)
        .map(|(i, _)| i)
        .collect();
    let mut i = 0;
    while i < primary_indices.len() {
        let idx = primary_indices[i];
        if notes[idx].pitch.is_none() || notes[idx].beam_level == 0 {
            i += 1;
            continue;
        }
        let mut j = i;
        while j + 1 < primary_indices.len() {
            let nxt = primary_indices[j + 1];
            if notes[nxt].pitch.is_some()
                && notes[nxt].beam_level > 0
                && notes[nxt].stem_dir == notes[idx].stem_dir
            {
                j += 1;
            } else {
                break;
            }
        }
        if j > i {
            notes[primary_indices[i]].beam_begin = true;
            for k in (i + 1)..j {
                notes[primary_indices[k]].beam_continue = true;
            }
            notes[primary_indices[j]].beam_end = true;
        }
        i = j + 1;
    }
}

fn empty_measure_voice(staff_num: u8, voice_num: u8, expected_ticks: i64, divisions: i32) -> SolvedVoice {
    let _ = divisions;
    SolvedVoice {
        staff: staff_num,
        voice: voice_num,
        notes: vec![SolvedNote {
            pitch: None,
            duration_ticks: expected_ticks,
            note_type: NoteType::Whole,
            dots: 0,
            is_chord_member: false,
            is_whole_measure_rest: true,
            staff: staff_num,
            voice: voice_num,
            stem_dir: StemDir::None,
            accidental: None,
            beam_begin: false,
            beam_continue: false,
            beam_end: false,
            beam_level: 0,
            tie_start: false,
            tie_stop: false,
            slur_start: false,
            slur_stop: false,
            trill: false,
            staccato: false,
            accent: false,
            tuplet_actual: None,
            tuplet_normal: None,
            x: 0.0,
        }],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn voice_solver_guarantees_closed_measure_and_handles_inline_treble_clef() {
        let mut stats = SymbolStats::default();
        // Piano LH measure starting in Bass clef, switching mid-measure at x=120 to Treble clef!
        // Note at x=180 on staff_step 1 (bottom space): in Bass = A2, in Treble = F4!
        let raw = vec![RawMeasureContent {
            page_index: 0,
            system_index: 0,
            staff_in_system: 0,
            measure_in_system: 0,
            global_measure: 1,
            x0: 0,
            x1: 400,
            barline_after: BarlineKind::Regular,
            clefs: vec![
                crate::types::ClefChange { x: 40, clef: ClefKind::Bass, is_cue: false },
                crate::types::ClefChange { x: 120, clef: ClefKind::Treble, is_cue: true },
            ],
            key_sig: Some(KeySignature { fifths: -1, canceled_naturals: 0 }),
            time_sig: Some(TimeSignature { beats: 3, beat_type: 4 }),
            noteheads: vec![RawNotehead {
                x: 180.0,
                y: 120.0,
                staff_step: 1,
                hollow: false,
                whole_like: false,
                dots: 0,
                accidental: None,
                stem_dir: StemDir::Up,
                stem_x: Some(186.0),
                beam_count: 0,
                flag_count: 0,
                has_staccato: false,
                has_accent: false,
                confidence: 0.9,
            }],
            rests: Vec::new(),
            markings: Vec::new(),
        }];
        let pdefs = vec![LogicalPartDef {
            id: "P1".into(),
            name: "Piano".into(),
            abbreviation: "Pno.".into(),
            staff_indices: vec![0],
        }];
        let parts = solve_score(&pdefs, &raw, 1, &mut stats);
        let m1 = &parts[0].measures[0];
        let v = &m1.voices[0];
        let total: i64 = v.notes.iter().filter(|n| !n.is_chord_member).map(|n| n.duration_ticks).sum();
        assert_eq!(total, m1.expected_ticks, "measure must close strictly to 3/4");
        let pitch = v.notes[0].pitch.unwrap();
        assert_eq!((pitch.step, pitch.octave), ('F', 4), "inline treble clef must map bottom space to F4, not A2");
    }

    #[test]
    fn voice_solver_repairs_excess_duration_to_zero_overflow() {
        let mut stats = SymbolStats::default();
        // 5 quarter notes packed into a 3/4 measure -> must close strictly to 144 ticks!
        let heads: Vec<RawNotehead> = (0..5)
            .map(|i| RawNotehead {
                x: 100.0 + i as f32 * 40.0,
                y: 100.0,
                staff_step: 2,
                hollow: false,
                whole_like: false,
                dots: 0,
                accidental: None,
                stem_dir: StemDir::Up,
                stem_x: Some(106.0 + i as f32 * 40.0),
                beam_count: 0,
                flag_count: 0,
                has_staccato: false,
                has_accent: false,
                confidence: 0.9,
            })
            .collect();
        let raw = vec![RawMeasureContent {
            page_index: 0,
            system_index: 0,
            staff_in_system: 0,
            measure_in_system: 0,
            global_measure: 1,
            x0: 0,
            x1: 400,
            barline_after: BarlineKind::Regular,
            clefs: vec![],
            key_sig: Some(KeySignature { fifths: -1, canceled_naturals: 0 }),
            time_sig: Some(TimeSignature { beats: 3, beat_type: 4 }),
            noteheads: heads,
            rests: vec![],
            markings: vec![],
        }];
        let pdefs = vec![LogicalPartDef {
            id: "P1".into(),
            name: "Violin".into(),
            abbreviation: "Vln.".into(),
            staff_indices: vec![0],
        }];
        let parts = solve_score(&pdefs, &raw, 1, &mut stats);
        let m1 = &parts[0].measures[0];
        let total: i64 = m1.voices[0].notes.iter().filter(|n| !n.is_chord_member).map(|n| n.duration_ticks).sum();
        assert_eq!(total, 144);
        assert!(m1.was_repaired);
    }
}
