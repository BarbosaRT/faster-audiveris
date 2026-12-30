use crate::types::{
    BarlineKind, BeamState, ClefKind, DynamicKind, KeySignature, MarkingKind, NoteType, Part,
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
    // Divide brace votes ONLY by systems that actually contain BOTH staves (i, i+1),
    // so cover/partial/single-staff pages cannot dilute a genuine grand-staff brace below 50%.
    let sys_staff_set: std::collections::HashSet<(usize, usize, usize)> = all_raw
        .iter()
        .map(|m| (m.page_index, m.system_index, m.staff_in_system))
        .collect();
    let unique_sys: std::collections::HashSet<(usize, usize)> = sys_staff_set
        .iter()
        .map(|&(p, s, _)| (p, s))
        .collect();

    let mut groups: Vec<(Vec<usize>, bool)> = Vec::new();
    let mut i = 0;
    while i < staff_count {
        let pair_sys = unique_sys
            .iter()
            .filter(|&&(p, s)| sys_staff_set.contains(&(p, s, i)) && sys_staff_set.contains(&(p, s, i + 1)))
            .count()
            .max(1);
        let votes = brace_votes.get(i).copied().unwrap_or(0);
        let has_brace = votes * 2 >= pair_sys
            || (staff_count == 3
                && i == 1
                && majority_clefs == [ClefKind::Treble, ClefKind::Treble, ClefKind::Bass]
                && (votes >= 1 || pair_sys >= 1));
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
        let mut prev_barline_double = false;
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

            // Detect key change at system starts AND immediately after double barlines.
            if gm > 1 {
                let mut kc: HashMap<i8, usize> = HashMap::new();
                for m in raw_measures.iter().filter(|m| {
                    m.global_measure == gm && (m.measure_in_system == 0 || prev_barline_double)
                }) {
                    if let Some(KeySignature { fifths, .. }) = m.key_sig {
                        *kc.entry(fifths).or_insert(0) += 1;
                    }
                }
                if let Some((best_f, cnt)) = kc.into_iter().max_by_key(|&(_, c)| c) {
                    let min_votes = if prev_barline_double && part_defs.len() == 1 { 1 } else { 2 };
                    if cnt >= min_votes && best_f != active_key {
                        active_key = best_f;
                        emit_key = Some(best_f);
                        stats.key_changes += 1;
                    }
                }

                // Detect mid-score time signature changes via majority vote across staves.
                let mut tc: HashMap<(u8, u8), usize> = HashMap::new();
                for m in raw_measures.iter().filter(|m| m.global_measure == gm) {
                    if let Some(ts) = m.time_sig {
                        *tc.entry((ts.beats, ts.beat_type)).or_insert(0) += 1;
                    }
                }
                if let Some(((b, bt), cnt)) = tc.into_iter().max_by_key(|&(_, c)| c) {
                    let new_ts = TimeSignature { beats: b, beat_type: bt };
                    let min_votes = if part_defs.len() == 1 { 1 } else { 2 };
                    if cnt >= min_votes && new_ts != active_ts {
                        active_ts = new_ts;
                        emit_ts = Some(new_ts);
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
                let mut inline_for_notes: Vec<(i32, ClefKind)> = Vec::new();
                let inline_x_thresh = raw.x0 + ((raw.x1 - raw.x0) / 8).clamp(35, 90);
                for cc in &raw.clefs {
                    stats.clefs_detected += 1;
                    if cc.is_cue || (raw.measure_in_system == 0 && cc.x > inline_x_thresh) {
                        if cc.clef != *clef_timeline.last().map(|(_, c)| c).unwrap_or(&start_clef) {
                            clef_timeline.push((cc.x, cc.clef));
                            inline_for_notes.push((cc.x, cc.clef));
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
                let mut trill_centers: Vec<f32> = Vec::new();
                let mut slur_spans: Vec<(f32, f32)> = Vec::new();
                for mk in &raw.markings {
                    match mk.kind {
                        MarkingKind::Trill => {
                            trills_count += 1;
                            stats.trills += 1;
                            trill_centers.push(0.5 * (mk.x + mk.end_x));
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
                let trill_max_dx = ((raw.x1 - raw.x0) as f32 * 0.22).clamp(40.0, 96.0);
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
                    &trill_centers,
                    trill_max_dx,
                    &slur_spans,
                    stats,
                );
                // Attach inline mid-measure clef changes to the first primary note at/after `cx`
                // (or emit at measure start if no note follows on that staff).
                for (cx, ck) in inline_for_notes {
                    let mut placed = false;
                    if let Some(first_voice) = st_voices.first_mut() {
                        if let Some(note) = first_voice
                            .notes
                            .iter_mut()
                            .find(|n| !n.is_chord_member && n.x >= cx as f32 && n.clef_before.is_none())
                        {
                            note.clef_before = Some(ck);
                            placed = true;
                        }
                    }
                    if !placed {
                        m_clefs_emit.push((staff_num, ck, true));
                    }
                }
                if repaired {
                    was_repaired = true;
                    stats.repaired_measures += 1;
                }
                voices.append(&mut st_voices);
            }

            prev_barline_double = barline_after == BarlineKind::Double;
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
        beam_left: u8,
        beam_right: u8,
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
    trill_centers: &[f32],
    trill_max_dx: f32,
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

        if let Some(RawEvent::Chord { heads, raw_ticks, beam_count, beam_left, beam_right, .. }) = merged {
            // Avoid exact duplicate staff_step in same chord; take duration from highest-confidence head.
            if heads.iter().all(|k| k.staff_step != h.staff_step) {
                let prev_best_conf = heads.iter().map(|k| k.confidence).fold(0.0f32, f32::max);
                heads.push(h.clone());
                if h.confidence > prev_best_conf {
                    let note_type = if h.hollow {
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
                    *raw_ticks = ticks.max(3);
                    *beam_count = h.beam_count;
                    *beam_left = h.beam_left;
                    *beam_right = h.beam_right;
                }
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
                beam_left: h.beam_left,
                beam_right: h.beam_right,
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

    let (res_voices, repaired) = if two_voices {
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
        let (sv1, r1) = finalize_voice(v1_ev, clef_timeline, key_fifths, staff_num, voice_base, expected_ticks, divisions, has_tuplet_three, trill_centers, trill_max_dx, slur_spans);
        // Only attach trills to the primary/upper voice so a single `tr` is never duplicated.
        let (sv2, r2) = finalize_voice(v2_ev, clef_timeline, key_fifths, staff_num, voice_base + 1, expected_ticks, divisions, has_tuplet_three, &[], trill_max_dx, slur_spans);
        (vec![sv1, sv2], r1 || r2)
    } else {
        let mut all_ev = chords;
        all_ev.extend(rest_events);
        all_ev.sort_by(|a, b| a.x().total_cmp(&b.x()));
        let (sv1, r1) = finalize_voice(all_ev, clef_timeline, key_fifths, staff_num, voice_base, expected_ticks, divisions, has_tuplet_three, trill_centers, trill_max_dx, slur_spans);
        (vec![sv1], r1)
    };
    for v in &res_voices {
        for n in &v.notes {
            stats.emitted_dots += n.dots as usize;
            if n.trill {
                stats.emitted_trills += 1;
            }
        }
    }
    (res_voices, repaired)
}

/// Legal non-tuplet musical durations at `divisions = 48` (descending for greedy rest fill).
const LEGAL_DURS_48: &[(i64, NoteType, u8)] = &[
    (192, NoteType::Whole, 0),
    (144, NoteType::Half, 1),
    (96, NoteType::Half, 0),
    (72, NoteType::Quarter, 1),
    (48, NoteType::Quarter, 0),
    (36, NoteType::Eighth, 1),
    (24, NoteType::Eighth, 0),
    (18, NoteType::Sixteenth, 1),
    (12, NoteType::Sixteenth, 0),
    (9, NoteType::ThirtySecond, 1),
    (6, NoteType::ThirtySecond, 0),
    (3, NoteType::SixtyFourth, 0),
];

/// Exact 3:2 triplet durations at `divisions = 48` (no rounding error!).
const TRIPLET_DURS_48: &[(i64, NoteType)] = &[
    (64, NoteType::Half),
    (32, NoteType::Quarter),
    (16, NoteType::Eighth),
    (8, NoteType::Sixteenth),
    (4, NoteType::ThirtySecond),
    (2, NoteType::SixtyFourth),
];

fn lookup_legal_note_type(ticks: i64, divisions: i32, is_triplet: bool) -> (NoteType, u8) {
    if divisions == 48 {
        if is_triplet {
            for &(t, nt) in TRIPLET_DURS_48 {
                if t == ticks {
                    return (nt, 0);
                }
            }
        } else {
            for &(t, nt, dots) in LEGAL_DURS_48 {
                if t == ticks {
                    return (nt, dots);
                }
            }
        }
    }
    NoteType::from_ticks(ticks, divisions)
}

fn is_legal_duration(ticks: i64, divisions: i32) -> bool {
    if divisions != 48 {
        return true;
    }
    LEGAL_DURS_48.iter().any(|&(t, _, _)| t == ticks)
}

/// Decomposes any remaining deficit `gap` into exact legal rest durations (e.g. 120 -> [96, 24]).
fn decompose_legal_rests(mut gap: i64, start_x: f32) -> Vec<RawEvent> {
    let mut out = Vec::new();
    let mut idx = 0usize;
    while gap > 0 {
        if let Some(&(t, _, _)) = LEGAL_DURS_48.iter().find(|&&(t, _, _)| t <= gap) {
            out.push(RawEvent::Rest {
                x: start_x + idx as f32 * 4.0,
                raw_ticks: t,
                is_whole_measure: false,
            });
            gap -= t;
            idx += 1;
        } else {
            break;
        }
    }
    out
}

/// Dynamic-programming quantizer: assigns strictly legal musical durations summing to `expected_ticks`
/// while minimizing total squared log-ratio distortion from raw detected durations and strongly
/// penalizing synthetic dots on events that had NO raw augmentation dot detected on the page.
fn quantize_events_dp(events: &mut [RawEvent], expected_ticks: i64) -> bool {
    let n = events.len();
    if n == 0 || expected_ticks <= 0 || expected_ticks % 3 != 0 {
        return false;
    }
    let legal: Vec<i64> = LEGAL_DURS_48
        .iter()
        .map(|&(t, _, _)| t)
        .filter(|&t| t <= expected_ticks)
        .collect();
    if legal.is_empty() || (n as i64) * 3 > expected_ticks {
        return false;
    }

    let raw_has_dot: Vec<bool> = events
        .iter()
        .map(|e| match e {
            RawEvent::Chord { heads, .. } => heads.iter().any(|h| h.dots > 0),
            RawEvent::Rest { .. } => false,
        })
        .collect();

    let units = (expected_ticks / 3) as usize;
    let inf = f64::INFINITY;
    let mut dp = vec![vec![inf; units + 1]; n + 1];
    let mut choice = vec![vec![0i64; units + 1]; n + 1];
    dp[0][0] = 0.0;

    for i in 0..n {
        let raw_t = events[i].ticks().max(3) as f64;
        let dotted_raw = raw_has_dot[i];
        let rem_min = (n - 1 - i) as usize; // each remaining event needs >= 1 unit (3 ticks)
        for s in i..=units.saturating_sub(rem_min) {
            let base = dp[i][s];
            if !base.is_finite() {
                continue;
            }
            for &d in &legal {
                let du = (d / 3) as usize;
                let ns = s + du;
                if ns + rem_min > units {
                    continue;
                }
                let ratio = d as f64 / raw_t;
                let mut cost = ratio.ln().powi(2);
                let is_dotted = matches!(d, 9 | 18 | 36 | 72 | 144);
                if is_dotted && !dotted_raw {
                    // Strongly discourage inventing dots when no augmentation dot was detected!
                    cost += 0.48;
                } else if !is_dotted && dotted_raw {
                    cost += 0.12;
                } else if d == 3 {
                    cost += 0.05;
                }
                if base + cost < dp[i + 1][ns] {
                    dp[i + 1][ns] = base + cost;
                    choice[i + 1][ns] = d;
                }
            }
        }
    }

    if !dp[n][units].is_finite() {
        return false;
    }
    let mut cur = units;
    for i in (1..=n).rev() {
        let d = choice[i][cur];
        events[i - 1].set_ticks(d);
        cur -= (d / 3) as usize;
    }
    true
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
    trill_centers: &[f32],
    trill_max_dx: f32,
    slur_spans: &[(f32, f32)],
) -> (SolvedVoice, bool) {
    if events.is_empty() {
        return (empty_measure_voice(staff_num, voice_num, expected_ticks, divisions), false);
    }

    let mut repaired = false;
    let mut triplet_applied: Vec<bool> = vec![false; events.len()];
    let mut triplet_flags: Vec<(bool, bool)> = vec![(false, false); events.len()]; // (start, stop)

    // Only apply 3:2 triplet scaling when '3' was detected AND exact triplet durations close the measure!
    let raw_sum: i64 = events.iter().map(|e| e.ticks()).sum();
    if has_tuplet_three && divisions == 48 && raw_sum != expected_ticks {
        let scaled_sum: i64 = events
            .iter()
            .map(|e| (e.ticks() * 2 + 1) / 3)
            .sum();
        let all_triplet_legal = events.iter().all(|e| {
            let t = (e.ticks() * 2 + 1) / 3;
            TRIPLET_DURS_48.iter().any(|&(lt, _)| lt == t)
        });
        if all_triplet_legal && scaled_sum == expected_ticks {
            for (i, ev) in events.iter_mut().enumerate() {
                ev.set_ticks((ev.ticks() * 2 + 1) / 3);
                triplet_applied[i] = true;
            }
            for chunk in (0..events.len()).collect::<Vec<_>>().chunks(3) {
                if chunk.len() == 3 {
                    triplet_flags[chunk[0]].0 = true;
                    triplet_flags[chunk[2]].1 = true;
                }
            }
        }
    }

    let cur_sum: i64 = events.iter().map(|e| e.ticks()).sum();
    let any_illegal = events
        .iter()
        .enumerate()
        .any(|(i, e)| !triplet_applied[i] && !is_legal_duration(e.ticks(), divisions));

    if cur_sum < expected_ticks && !any_illegal {
        let gap = expected_ticks - cur_sum;
        if events.len() == 1 && matches!(events[0], RawEvent::Rest { .. }) {
            events[0].set_ticks(expected_ticks);
        } else if divisions == 48 && gap % 3 == 0 {
            let last_x = events.last().map(|e| e.x()).unwrap_or(0.0) + 10.0;
            let extra = decompose_legal_rests(gap, last_x);
            let k = extra.len();
            events.extend(extra);
            triplet_applied.resize(events.len(), false);
            triplet_flags.resize(events.len(), (false, false));
            let _ = k;
        } else {
            let last_x = events.last().map(|e| e.x()).unwrap_or(0.0) + 10.0;
            events.push(RawEvent::Rest {
                x: last_x,
                raw_ticks: gap,
                is_whole_measure: false,
            });
            triplet_applied.push(false);
            triplet_flags.push((false, false));
        }
        repaired = true;
    } else if cur_sum != expected_ticks || any_illegal {
        // Excess duration or non-standard raw sum: quantize strictly onto legal musical durations!
        let max_events = (expected_ticks / 3).max(1) as usize;
        if events.len() > max_events {
            // Prefer keeping pitched chords over redundant rests, then highest-confidence chords.
            let mut ranked: Vec<(usize, u8, i32)> = events
                .iter()
                .enumerate()
                .map(|(i, e)| match e {
                    RawEvent::Chord { heads, .. } => {
                        let conf = (heads.iter().map(|h| h.confidence).fold(0.0f32, f32::max) * 1000.0) as i32;
                        (i, 0u8, -conf)
                    }
                    RawEvent::Rest { .. } => (i, 1u8, 0),
                })
                .collect();
            ranked.sort_by_key(|&(_, kind, neg_c)| (kind, neg_c));
            let mut keep: Vec<usize> = ranked.into_iter().take(max_events).map(|(i, _, _)| i).collect();
            keep.sort_unstable();
            events = keep.into_iter().map(|i| events[i].clone()).collect();
        }
        triplet_applied = vec![false; events.len()];
        triplet_flags = vec![(false, false); events.len()];

        if !quantize_events_dp(&mut events, expected_ticks) {
            // Defensive fallback (non-48 divisions or non-multiple-of-3 expected_ticks)
            let total_before: i64 = events.iter().map(|e| e.ticks()).sum();
            let scale = expected_ticks as f64 / total_before.max(1) as f64;
            let n = events.len();
            let mut allocated = 0i64;
            for (i, ev) in events.iter_mut().enumerate() {
                if i + 1 == n {
                    ev.set_ticks((expected_ticks - allocated).max(1));
                } else {
                    let rem_min = (n - 1 - i) as i64 * 3;
                    let target = ((ev.ticks() as f64 * scale).round() as i64 / 3 * 3).max(3);
                    let clamped = target.min((expected_ticks - allocated - rem_min).max(1));
                    ev.set_ticks(clamped);
                    allocated += clamped;
                }
            }
        }
        repaired = true;
    }

    // Resolve final pitches using active clef timeline + key signature + measure-local accidental memory!
    let ks = KeySignature {
        fifths: key_fifths,
        canceled_naturals: 0,
    };
    let mut accidental_state: HashMap<i32, i8> = HashMap::new(); // diatonic -> active alter
    let mut notes_out: Vec<SolvedNote> = Vec::new();
    let mut beam_meta: Vec<(usize, u8, u8)> = Vec::new(); // (note_idx, beam_left, beam_right)

    for (idx, ev) in events.into_iter().enumerate() {
        let is_trip = triplet_applied.get(idx).copied().unwrap_or(false);
        let (trip_start, trip_stop) = triplet_flags.get(idx).copied().unwrap_or((false, false));

        match ev {
            RawEvent::Rest {
                x,
                raw_ticks,
                is_whole_measure,
                ..
            } => {
                let (nt, dots) = lookup_legal_note_type(raw_ticks, divisions, is_trip);
                let is_wm = is_whole_measure && raw_ticks == expected_ticks;
                notes_out.push(SolvedNote {
                    pitch: None,
                    duration_ticks: raw_ticks,
                    note_type: if is_wm { NoteType::Whole } else { nt },
                    dots: if is_wm { 0 } else { dots },
                    is_chord_member: false,
                    is_whole_measure_rest: is_wm,
                    staff: staff_num,
                    voice: voice_num,
                    stem_dir: StemDir::None,
                    accidental: None,
                    beam_begin: false,
                    beam_continue: false,
                    beam_end: false,
                    beam_level: 0,
                    beam_states: Vec::new(),
                    tie_start: false,
                    tie_stop: false,
                    slur_start: false,
                    slur_stop: false,
                    trill: false,
                    staccato: false,
                    accent: false,
                    tuplet_actual: if is_trip { Some(3) } else { None },
                    tuplet_normal: if is_trip { Some(2) } else { None },
                    tuplet_start: trip_start,
                    tuplet_stop: trip_stop,
                    clef_before: None,
                    x,
                });
            }
            RawEvent::Chord {
                x,
                stem_dir,
                raw_ticks,
                beam_count,
                beam_left,
                beam_right,
                mut heads,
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
                let (nt, dots) = lookup_legal_note_type(raw_ticks, divisions, is_trip);
                // Keep beam level strictly consistent with the finalized rhythmic note type!
                let type_max_beams = match nt {
                    NoteType::Eighth => 1,
                    NoteType::Sixteenth => 2,
                    NoteType::ThirtySecond => 3,
                    NoteType::SixtyFourth => 3,
                    _ => 0,
                };
                let final_beam_level = beam_count.min(type_max_beams);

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

                    let note_idx = notes_out.len();
                    if hi == 0 {
                        beam_meta.push((note_idx, beam_left, beam_right));
                    }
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
                        beam_level: if hi == 0 { final_beam_level } else { 0 },
                        beam_states: Vec::new(),
                        tie_start: false,
                        tie_stop: false,
                        slur_start: false,
                        slur_stop: false,
                        trill: false,
                        staccato: hi == 0 && h.has_staccato,
                        accent: hi == 0 && h.has_accent,
                        tuplet_actual: if is_trip { Some(3) } else { None },
                        tuplet_normal: if is_trip { Some(2) } else { None },
                        tuplet_start: hi == 0 && trip_start,
                        tuplet_stop: hi == 0 && trip_stop,
                        clef_before: None,
                        x,
                    });
                }
            }
        }
    }

    // Assign multi-level beam groups (`number="1"`, `"2"`, `"3"`, hooks) respecting pixel connectivity.
    assign_beam_groups(&mut notes_out, &beam_meta);

    // Attach each detected trill marking 1-to-1 to the nearest primary pitched note within `trill_max_dx`.
    for &tx in trill_centers {
        if let Some((idx, _)) = notes_out
            .iter()
            .enumerate()
            .filter(|(_, n)| !n.is_chord_member && n.pitch.is_some() && !n.trill)
            .map(|(i, n)| (i, (n.x - tx).abs()))
            .filter(|&(_, dx)| dx <= trill_max_dx)
            .min_by(|a, b| a.1.total_cmp(&b.1))
        {
            notes_out[idx].trill = true;
        }
    }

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

fn assign_beam_groups(notes: &mut [SolvedNote], beam_meta: &[(usize, u8, u8)]) {
    let conn_map: HashMap<usize, (u8, u8)> = beam_meta
        .iter()
        .map(|&(idx, bl, br)| (idx, (bl, br)))
        .collect();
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
            let cur = primary_indices[j];
            let nxt = primary_indices[j + 1];
            if notes[nxt].pitch.is_none()
                || notes[nxt].beam_level == 0
                || notes[nxt].stem_dir != notes[idx].stem_dir
            {
                break;
            }
            // Respect pixel-level beam continuity when beam_left/beam_right were observed!
            let (_, cur_br) = conn_map.get(&cur).copied().unwrap_or((0, 0));
            let (nxt_bl, _) = conn_map.get(&nxt).copied().unwrap_or((0, 0));
            let has_pixel_info = cur_br > 0 || nxt_bl > 0 || conn_map.get(&cur).copied().unwrap_or((0, 0)).0 > 0;
            if has_pixel_info && (cur_br == 0 || nxt_bl == 0) {
                break;
            }
            j += 1;
        }
        if j > i {
            let group_len = j - i + 1;
            for k in 0..group_len {
                let nidx = primary_indices[i + k];
                let lv = notes[nidx].beam_level.min(3);
                let mut states = Vec::with_capacity(lv as usize);
                for level in 1..=lv {
                    let has_prev = k > 0 && notes[primary_indices[i + k - 1]].beam_level >= level;
                    let has_next =
                        k + 1 < group_len && notes[primary_indices[i + k + 1]].beam_level >= level;
                    let st = match (has_prev, has_next) {
                        (false, true) => BeamState::Begin,
                        (true, true) => BeamState::Continue,
                        (true, false) => BeamState::End,
                        (false, false) => {
                            if k + 1 < group_len {
                                BeamState::ForwardHook
                            } else {
                                BeamState::BackwardHook
                            }
                        }
                    };
                    states.push(st);
                }
                if let Some(&first) = states.first() {
                    notes[nidx].beam_begin = first == BeamState::Begin;
                    notes[nidx].beam_continue = first == BeamState::Continue;
                    notes[nidx].beam_end = first == BeamState::End;
                }
                notes[nidx].beam_states = states;
            }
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
            beam_states: Vec::new(),
            tie_start: false,
            tie_stop: false,
            slur_start: false,
            slur_stop: false,
            trill: false,
            staccato: false,
            accent: false,
            tuplet_actual: None,
            tuplet_normal: None,
            tuplet_start: false,
            tuplet_stop: false,
            clef_before: None,
            x: 0.0,
        }],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_head(x: f32, step: i32, beam_count: u8, beam_left: u8, beam_right: u8) -> RawNotehead {
        RawNotehead {
            x,
            y: 120.0,
            staff_step: step,
            hollow: false,
            whole_like: false,
            dots: 0,
            accidental: None,
            stem_dir: StemDir::Up,
            stem_x: Some(x + 6.0),
            beam_count,
            beam_left,
            beam_right,
            flag_count: 0,
            has_staccato: false,
            has_accent: false,
            confidence: 0.9,
        }
    }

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
            noteheads: vec![mk_head(180.0, 1, 0, 0, 0)],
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
        assert_eq!(v.notes[0].clef_before, Some(ClefKind::Treble));
        // Residual rest deficit of 96 ticks must emit a clean legal half rest (96), not odd duration.
        assert_eq!(v.notes[1].duration_ticks, 96);
        assert_eq!(v.notes[1].note_type, NoteType::Half);
    }

    #[test]
    fn voice_solver_repairs_excess_duration_to_zero_overflow_and_zero_type_mismatch() {
        let mut stats = SymbolStats::default();
        // 5 quarter notes packed into a 3/4 measure -> DP must quantize to legal durations summing to 144!
        let heads: Vec<RawNotehead> = (0..5)
            .map(|i| mk_head(100.0 + i as f32 * 40.0, 2, 0, 0, 0))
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
            markings: vec![crate::types::RawMarking {
                x: 100.0,
                y: 160.0,
                end_x: 240.0,
                kind: MarkingKind::Wedge(WedgeKind::Crescendo),
            }],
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
        let score = crate::types::Score {
            title: "DP Test".into(),
            divisions: 48,
            parts,
            pages_processed: 1,
            systems_detected: 1,
            staves_detected: 1,
            raw_measures_detected: 1,
            timings: Default::default(),
            symbol_stats: stats,
        };
        let xml = crate::musicxml::render_musicxml(&score);
        let metrics = crate::benchmark::analyze_musicxml_str(&xml, "dp").unwrap();
        assert_eq!(metrics.valid_measures, 1);
        assert_eq!(metrics.duration_type_mismatches, 0, "XML:\n{xml}");
        assert_eq!(metrics.unclosed_wedges, 0, "wedges must be closed");
    }

    #[test]
    fn emits_multilevel_beams_and_respects_pixel_beam_breaks() {
        let mut stats = SymbolStats::default();
        // Beat 1: 8th (b=1, r=1) + 16th (b=2, l=2, r=2) + 16th (b=2, l=2, r=0) -> breaks before Beat 2!
        // Beat 2: 2 x 8th beamed (b=1, r=1; b=1, l=1, r=0)
        let heads = vec![
            mk_head(60.0, 2, 1, 0, 1),
            mk_head(90.0, 3, 2, 1, 2),
            mk_head(115.0, 4, 2, 2, 0),
            mk_head(170.0, 5, 1, 0, 1),
            mk_head(205.0, 4, 1, 1, 0),
        ];
        let raw = vec![RawMeasureContent {
            page_index: 0,
            system_index: 0,
            staff_in_system: 0,
            measure_in_system: 0,
            global_measure: 1,
            x0: 0,
            x1: 300,
            barline_after: BarlineKind::Regular,
            clefs: vec![crate::types::ClefChange { x: 20, clef: ClefKind::Treble, is_cue: false }],
            key_sig: None,
            time_sig: Some(TimeSignature { beats: 2, beat_type: 4 }),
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
        let ns = &parts[0].measures[0].voices[0].notes;
        assert_eq!(ns[0].beam_states, vec![BeamState::Begin]);
        assert_eq!(ns[1].beam_states, vec![BeamState::Continue, BeamState::Begin]);
        assert_eq!(ns[2].beam_states, vec![BeamState::End, BeamState::End]);
        assert_eq!(ns[3].beam_states, vec![BeamState::Begin]);
        assert_eq!(ns[4].beam_states, vec![BeamState::End]);
        let score = crate::types::Score {
            title: "Beam Test".into(),
            divisions: 48,
            parts,
            pages_processed: 1,
            systems_detected: 1,
            staves_detected: 1,
            raw_measures_detected: 1,
            timings: Default::default(),
            symbol_stats: stats,
        };
        let xml = crate::musicxml::render_musicxml(&score);
        let metrics = crate::benchmark::analyze_musicxml_str(&xml, "beams").unwrap();
        assert_eq!(metrics.secondary_beams, 2);
        assert_eq!(metrics.duration_type_mismatches, 0);
        assert_eq!(metrics.valid_measures, 1);
    }

    #[test]
    fn emits_exact_triplet_and_mid_measure_inline_clef_position() {
        let mut stats = SymbolStats::default();
        // 3 eighth notes with triplet '3' in 1/4 = 3 * 16 = 48 ticks exact!
        let heads = vec![
            mk_head(80.0, 2, 1, 0, 1),
            mk_head(110.0, 3, 1, 1, 1),
            mk_head(140.0, 4, 1, 1, 0),
        ];
        let raw = vec![RawMeasureContent {
            page_index: 0,
            system_index: 0,
            staff_in_system: 0,
            measure_in_system: 0,
            global_measure: 1,
            x0: 0,
            x1: 300,
            barline_after: BarlineKind::Regular,
            clefs: vec![
                crate::types::ClefChange { x: 20, clef: ClefKind::Bass, is_cue: false },
                crate::types::ClefChange { x: 100, clef: ClefKind::Treble, is_cue: true },
            ],
            key_sig: None,
            time_sig: Some(TimeSignature { beats: 1, beat_type: 4 }),
            noteheads: heads,
            rests: vec![],
            markings: vec![crate::types::RawMarking {
                x: 110.0,
                y: 60.0,
                end_x: 118.0,
                kind: MarkingKind::TupletThree,
            }],
        }];
        let pdefs = vec![LogicalPartDef {
            id: "P1".into(),
            name: "Piano".into(),
            abbreviation: "Pno.".into(),
            staff_indices: vec![0],
        }];
        let parts = solve_score(&pdefs, &raw, 1, &mut stats);
        let ns = &parts[0].measures[0].voices[0].notes;
        assert_eq!(ns.len(), 3);
        assert_eq!(ns[0].duration_ticks, 16);
        assert!(ns[0].tuplet_start && ns[2].tuplet_stop);
        assert_eq!(ns[0].clef_before, None);
        assert_eq!(ns[1].clef_before, Some(ClefKind::Treble));
        let score = crate::types::Score {
            title: "Triplet Test".into(),
            divisions: 48,
            parts,
            pages_processed: 1,
            systems_detected: 1,
            staves_detected: 1,
            raw_measures_detected: 1,
            timings: Default::default(),
            symbol_stats: stats,
        };
        let xml = crate::musicxml::render_musicxml(&score);
        let metrics = crate::benchmark::analyze_musicxml_str(&xml, "triplet").unwrap();
        assert_eq!(metrics.valid_measures, 1);
        assert_eq!(metrics.duration_type_mismatches, 0);
        // Inline clef must appear AFTER note 1's </note> tag, not before note 1.
        let note1_end = xml.find("</note>").unwrap();
        let inline_g = xml.find("<sign>G</sign>").unwrap();
        assert!(inline_g > note1_end, "inline treble clef should be emitted mid-measure");
    }

    #[test]
    fn infers_violin_and_piano_on_three_staff_system_and_avoids_synthetic_dots() {
        let mut stats = SymbolStats::default();
        // 3 staves with [G2, G2, F4] -> Violin + Piano (2st) even without majority brace votes!
        let make_m = |st: usize, clef: ClefKind| RawMeasureContent {
            page_index: 0,
            system_index: 0,
            staff_in_system: st,
            measure_in_system: 0,
            global_measure: 1,
            x0: 0,
            x1: 400,
            barline_after: BarlineKind::Regular,
            clefs: vec![crate::types::ClefChange { x: 20, clef, is_cue: false }],
            key_sig: None,
            time_sig: Some(TimeSignature { beats: 3, beat_type: 4 }),
            // 5 undotted 8ths (=120) + 1 trill offset by 32 px from note 1!
            noteheads: (0..5).map(|i| mk_head(80.0 + i as f32 * 50.0, 2, 1, 0, 0)).collect(),
            rests: vec![],
            markings: if st == 0 {
                vec![crate::types::RawMarking {
                    x: 108.0,
                    y: 40.0,
                    end_x: 128.0,
                    kind: MarkingKind::Trill,
                }]
            } else {
                vec![]
            },
        };
        let raw = vec![
            make_m(0, ClefKind::Treble),
            make_m(1, ClefKind::Treble),
            make_m(2, ClefKind::Bass),
        ];
        let pdefs = infer_logical_parts(3, &[0, 0, 0], &raw);
        assert_eq!(pdefs.len(), 2);
        assert_eq!(pdefs[0].name, "Violin");
        assert_eq!(pdefs[1].name, "Piano");
        assert_eq!(pdefs[1].staff_indices, vec![1, 2]);

        let parts = solve_score(&pdefs, &raw, 1, &mut stats);
        // Should close 5 undotted 8ths in 3/4 cleanly with a quarter rest (0 synthetic dots!)
        assert_eq!(stats.emitted_dots, 0);
        // Trill at center 118.0 attaches 1-to-1 to nearest Violin note!
        assert_eq!(stats.emitted_trills, 1);
        assert_eq!(parts[0].measures[0].voices[0].notes.iter().filter(|n| n.trill).count(), 1);
    }
}
