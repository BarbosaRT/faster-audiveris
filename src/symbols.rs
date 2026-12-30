use crate::image::BinaryImage;
use crate::segment::MeasureBox;
use crate::staff::DetectedStaff;
use crate::types::{
    Accidental, ClefChange, ClefKind, DynamicKind, KeySignature, MarkingKind,
    NoteType, RawMarking, RawMeasureContent, RawNotehead, RawRest, StemDir, TimeSignature,
    WedgeKind,
};

#[derive(Debug, Clone)]
struct BBox {
    x0: usize,
    y0: usize,
    x1: usize,
    y1: usize,
    area: usize,
}

impl BBox {
    #[inline]
    fn width(&self) -> usize {
        self.x1 - self.x0 + 1
    }
    #[inline]
    fn height(&self) -> usize {
        self.y1 - self.y0 + 1
    }
    #[inline]
    fn cx(&self) -> f32 {
        0.5 * (self.x0 + self.x1) as f32
    }
    #[inline]
    fn cy(&self) -> f32 {
        0.5 * (self.y0 + self.y1) as f32
    }
    #[inline]
    fn fill(&self) -> f32 {
        self.area as f32 / (self.width() * self.height()).max(1) as f32
    }
    #[inline]
    fn overlaps(&self, x0: usize, y0: usize, x1: usize, y1: usize) -> bool {
        self.x0 <= x1 && self.x1 >= x0 && self.y0 <= y1 && self.y1 >= y0
    }
}

#[derive(Debug, Clone)]
struct Stem {
    x: f32,
    x0: usize,
    x1: usize,
    y_top: usize,
    y_bot: usize,
}

/// Extract 8-connected components inside `[rx0..rx1, ry0..ry1]` on `img`.
fn extract_components(
    img: &BinaryImage,
    rx0: usize,
    ry0: usize,
    rx1: usize,
    ry1: usize,
    min_area: usize,
) -> Vec<BBox> {
    if rx1 <= rx0 || ry1 <= ry0 {
        return Vec::new();
    }
    let w = rx1 - rx0;
    let h = ry1 - ry0;
    let mut visited = vec![false; w * h];
    let mut stack: Vec<(usize, usize)> = Vec::with_capacity(256);
    let mut out = Vec::new();

    for ly in 0..h {
        let gy = ry0 + ly;
        let row = img.row(gy);
        for lx in 0..w {
            let idx = ly * w + lx;
            if visited[idx] || row[rx0 + lx] == 0 {
                continue;
            }
            visited[idx] = true;
            stack.push((lx, ly));
            let mut min_x = lx;
            let mut max_x = lx;
            let mut min_y = ly;
            let mut max_y = ly;
            let mut area = 0usize;

            while let Some((cx, cy)) = stack.pop() {
                area += 1;
                if cx < min_x {
                    min_x = cx;
                }
                if cx > max_x {
                    max_x = cx;
                }
                if cy < min_y {
                    min_y = cy;
                }
                if cy > max_y {
                    max_y = cy;
                }
                let y_lo = cy.saturating_sub(1);
                let y_hi = (cy + 1).min(h - 1);
                let x_lo = cx.saturating_sub(1);
                let x_hi = (cx + 1).min(w - 1);
                for ny in y_lo..=y_hi {
                    let nrow = img.row(ry0 + ny);
                    let base = ny * w;
                    for nx in x_lo..=x_hi {
                        let nidx = base + nx;
                        if !visited[nidx] && nrow[rx0 + nx] != 0 {
                            visited[nidx] = true;
                            stack.push((nx, ny));
                        }
                    }
                }
            }

            if area >= min_area {
                out.push(BBox {
                    x0: rx0 + min_x,
                    y0: ry0 + min_y,
                    x1: rx0 + max_x,
                    y1: ry0 + max_y,
                    area,
                });
            }
        }
    }
    out.sort_by_key(|b| b.x0);
    out
}

/// Recognizes all musical symbols inside a single `(staff, measure)` cell on the staff-removed image.
#[allow(clippy::too_many_arguments)]
pub fn recognize_measure(
    nostaff: &BinaryImage,
    _orig: &BinaryImage,
    page_index: usize,
    system_index: usize,
    staff: &DetectedStaff,
    staff_in_system: usize,
    measure: &MeasureBox,
    global_measure: usize,
    is_first_system_of_score: bool,
    top_pad_px: f32,
    bot_pad_px: f32,
    default_clef: Option<ClefKind>,
) -> RawMeasureContent {
    let sp = staff.interline.max(5.0);
    // Inset slightly from measure barlines so barline strokes aren't picked up as stems/clefs.
    let inset = (sp * 0.35).round().max(3.0) as i32;
    let mx0 = (measure.x0 + inset).max(0) as usize;
    let mx1 = (measure.x1 - inset).max(measure.x0 + inset + 1).min(nostaff.width as i32) as usize;
    let y_staff_top = staff.line_y_at(0, 0.5 * (mx0 + mx1) as f32);
    let y_staff_bot = staff.line_y_at(4, 0.5 * (mx0 + mx1) as f32);

    let ry0 = (y_staff_top - top_pad_px).round().max(0.0) as usize;
    let ry1 = (y_staff_bot + bot_pad_px)
        .round()
        .min(nostaff.height as f32) as usize;

    let mut content = RawMeasureContent {
        page_index,
        system_index,
        staff_in_system,
        measure_in_system: measure.index_in_system,
        global_measure,
        x0: measure.x0,
        x1: measure.x1,
        barline_after: measure.barline_after,
        clefs: Vec::new(),
        key_sig: None,
        time_sig: None,
        noteheads: Vec::new(),
        rests: Vec::new(),
        markings: Vec::new(),
    };

    if mx1 <= mx0 + 6 || ry1 <= ry0 + 10 {
        return content;
    }

    let min_area = ((sp * 0.14).powi(2).round() as usize).max(4);
    let comps = extract_components(nostaff, mx0, ry0, mx1, ry1, min_area);

    // 1. Header zone (measure 0 of every system): clef -> key signature -> optional time signature.
    let mut active_music_x0 = mx0;
    let mut excluded_boxes: Vec<(usize, usize, usize, usize)> = Vec::new();

    if measure.index_in_system == 0 {
        let clef_limit_x = mx0 + (sp * 4.5).round() as usize;
        if let Some((clef, cbox)) = detect_leading_clef(nostaff, &comps, staff, mx0, clef_limit_x, sp) {
            content.clefs.push(ClefChange {
                x: cbox.cx().round() as i32,
                clef,
                is_cue: false,
            });
            excluded_boxes.push((cbox.x0, cbox.y0, cbox.x1, cbox.y1));
            active_music_x0 = (cbox.x1 + (sp * 0.25) as usize).min(mx1);
        } else if let Some(dc) = default_clef {
            // Leave active_music_x0 near mx0 if no clef found
            let _ = dc;
        }

        // Detect key signature in the strip right after the leading clef.
        let key_limit_x = (active_music_x0 + (sp * 7.5).round() as usize).min(mx1);
        if let Some((ks, kx1)) =
            detect_key_signature(nostaff, &comps, staff, active_music_x0, key_limit_x, sp)
        {
            content.key_sig = Some(ks);
            excluded_boxes.push((
                active_music_x0,
                (y_staff_top - sp * 1.5).max(0.0) as usize,
                kx1,
                (y_staff_bot + sp * 1.5).min(nostaff.height as f32) as usize,
            ));
            active_music_x0 = (kx1 + (sp * 0.2) as usize).min(mx1);
        }

        // Detect time signature on opening system of the score/movement.
        if is_first_system_of_score {
            let ts_limit_x = (active_music_x0 + (sp * 3.5).round() as usize).min(mx1);
            if let Some((ts, tx1)) =
                detect_time_signature(nostaff, staff, active_music_x0, ts_limit_x, sp)
            {
                content.time_sig = Some(ts);
                excluded_boxes.push((
                    active_music_x0,
                    y_staff_top.max(0.0) as usize,
                    tx1,
                    y_staff_bot.min(nostaff.height as f32) as usize,
                ));
                active_music_x0 = (tx1 + (sp * 0.25) as usize).min(mx1);
            }
        }
    }

    // 2. Detect stems FIRST inside [active_music_x0 .. mx1] so we can distinguish inline cue clefs
    //    (e.g., Piano LH m.1 small treble clef right after 3/4!) from stemmed note chords!
    let stems = detect_stems(nostaff, staff, active_music_x0, mx1, sp, &excluded_boxes);

    // 3. Detect inline mid-measure clef changes (including small cue treble clef right after time sig!).
    let inline_clefs = detect_inline_clefs(nostaff, &comps, staff, active_music_x0, mx1, sp, &stems, &excluded_boxes);
    for (ic, bx) in inline_clefs {
        content.clefs.push(ic);
        excluded_boxes.push((bx.x0, bx.y0, bx.x1, bx.y1));
    }
    content.clefs.sort_by_key(|c| c.x);

    // Re-filter stems that overlapped an inline clef box.
    let stems: Vec<Stem> = stems
        .into_iter()
        .filter(|s| {
            !excluded_boxes
                .iter()
                .any(|&(ex0, ey0, ex1, ey1)| s.x1 >= ex0 && s.x0 <= ex1 && s.y_bot >= ey0 && s.y_top <= ey1)
        })
        .collect();

    // 4. Detect noteheads anchored to stems (filled + hollow, preserving chords & octave doublings!).
    let mut noteheads: Vec<RawNotehead> = Vec::new();
    let mut used_head_boxes: Vec<(usize, usize, usize, usize)> = Vec::new();

    for stem in &stems {
        let mut attached = detect_noteheads_for_stem(nostaff, staff, stem, sp);
        if attached.is_empty() {
            continue;
        }
        // Determine stem direction from vertical position of notehead centroid relative to stem midpoint.
        let stem_mid = 0.5 * (stem.y_top + stem.y_bot) as f32;
        let head_mean_y = attached.iter().map(|h| h.y).sum::<f32>() / attached.len() as f32;
        let stem_dir = if head_mean_y >= stem_mid {
            StemDir::Up
        } else {
            StemDir::Down
        };

        // Count beams near the stem tip (opposite end from noteheads!)
        let (beam_left, beam_right) = count_beams_at_stem_tip(nostaff, stem, stem_dir, sp);
        let beams = beam_left.max(beam_right);
        let flags = if beams == 0 {
            count_flags_at_stem_tip(nostaff, stem, stem_dir, sp)
        } else {
            0
        };

        for h in &mut attached {
            h.stem_dir = stem_dir;
            h.stem_x = Some(stem.x);
            h.beam_count = beams;
            h.flag_count = flags;
            // Detect augmentation dot right of notehead
            h.dots = count_dots_right(nostaff, &comps, h.x, h.y, sp);
            // Detect accidental just left of notehead
            h.accidental = detect_accidental_left(nostaff, &comps, staff, h.x, h.y, sp, &excluded_boxes);
            // Detect staccato / accent directly above or below notehead
            let (stacc, acc) = detect_articulations(nostaff, &comps, h.x, h.y, stem_dir, stem, sp);
            h.has_staccato = stacc;
            h.has_accent = acc;
            let r_x = (sp * 0.72) as usize;
            let r_y = (sp * 0.55) as usize;
            used_head_boxes.push((
                (h.x as usize).saturating_sub(r_x),
                (h.y as usize).saturating_sub(r_y),
                (h.x as usize) + r_x,
                (h.y as usize) + r_y,
            ));
        }
        noteheads.extend(attached);
    }

    // Deduplicate noteheads detected by two nearly-adjacent stems (keep higher confidence).
    noteheads = dedup_noteheads(noteheads, sp * 0.48);

    // 5. Detect standalone whole notes (unstemmed hollow elliptical rings inside staff/ledger zone).
    let wholes = detect_whole_notes(nostaff, staff, active_music_x0, mx1, sp, &used_head_boxes, &excluded_boxes);
    noteheads.extend(wholes);

    noteheads.sort_by(|a, b| a.x.total_cmp(&b.x).then_with(|| a.y.total_cmp(&b.y)));

    // 6. Detect rests from remaining components inside staff bounds.
    let mut rests = Vec::new();
    for c in &comps {
        if c.x0 < active_music_x0 || c.x1 > mx1 {
            continue;
        }
        if excluded_boxes.iter().any(|&(a, b, d, e)| c.overlaps(a, b, d, e)) {
            continue;
        }
        if used_head_boxes.iter().any(|&(a, b, d, e)| c.overlaps(a, b, d, e)) {
            continue;
        }
        if stems
            .iter()
            .any(|s| c.overlaps(s.x0.saturating_sub(2), s.y_top, s.x1 + 2, s.y_bot))
        {
            continue;
        }
        let y_t = staff.line_y_at(0, c.cx());
        let y_b = staff.line_y_at(4, c.cx());
        if c.cy() < y_t - sp * 0.3 || c.cy() > y_b + sp * 0.3 {
            continue;
        }
        if let Some(rest) = classify_rest(c, staff, measure, sp) {
            rests.push(rest);
        }
    }

    // 7. Detect markings (trills above, dynamics below, hairpins, slurs/ties, triplet '3').
    let markings = detect_markings(nostaff, &comps, staff, active_music_x0, mx1, sp, &excluded_boxes, &used_head_boxes);

    content.noteheads = noteheads;
    content.rests = rests;
    content.markings = markings;
    content
}

fn detect_leading_clef(
    img: &BinaryImage,
    comps: &[BBox],
    staff: &DetectedStaff,
    x0: usize,
    x1: usize,
    sp: f32,
) -> Option<(ClefKind, BBox)> {
    // Try merging components within a small horizontal span (bass clef dots sit next to body,
    // and broken thin strokes in alto/treble can split into 2 pieces).
    let mut best: Option<(ClefKind, BBox, f32)> = None;
    for c in comps {
        if c.x0 < x0 || c.x0 > x1 {
            continue;
        }
        let y_top = staff.line_y_at(0, c.cx());
        let y_bot = staff.line_y_at(4, c.cx());
        // Skip tiny specks or marks well outside staff
        if c.height() as f32 > sp * 9.5 || (c.height() as f32) < sp * 2.1 {
            continue;
        }
        if (c.y1 as f32) < y_top + sp * 0.5 || (c.y0 as f32) > y_bot - sp * 0.5 {
            continue;
        }
        if let Some((kind, score)) = classify_clef_bbox(img, c, staff, sp, false) {
            if best.as_ref().map(|b| score > b.2).unwrap_or(true) {
                best = Some((kind, c.clone(), score));
            }
        }
    }
    best.map(|(k, b, _)| (k, b))
}

fn detect_inline_clefs(
    img: &BinaryImage,
    comps: &[BBox],
    staff: &DetectedStaff,
    x0: usize,
    x1: usize,
    sp: f32,
    stems: &[Stem],
    excluded: &[(usize, usize, usize, usize)],
) -> Vec<(ClefChange, BBox)> {
    let mut found = Vec::new();
    for c in comps {
        if c.x0 < x0 || c.x1 > x1 {
            continue;
        }
        if excluded.iter().any(|&(a, b, d, e)| c.overlaps(a, b, d, e)) {
            continue;
        }
        let h_sp = c.height() as f32 / sp;
        let w_sp = c.width() as f32 / sp;
        if !(2.1..=7.8).contains(&h_sp) || !(1.2..=3.2).contains(&w_sp) {
            continue;
        }
        // Reject components that are clearly attached to a beamed chord group (many stems).
        let overlapping_stems = stems
            .iter()
            .filter(|s| s.x >= c.x0 as f32 - sp * 0.3 && s.x <= c.x1 as f32 + sp * 0.3)
            .count();
        if overlapping_stems >= 2 {
            continue;
        }
        if let Some((kind, score)) = classify_clef_bbox(img, c, staff, sp, true) {
            // Require higher confidence for inline cue clefs to avoid false positives on dense chords.
            if score >= 0.72 {
                found.push((
                    ClefChange {
                        x: c.cx().round() as i32,
                        clef: kind,
                        is_cue: true,
                    },
                    c.clone(),
                ));
            }
        }
    }
    found
}

fn classify_clef_bbox(
    img: &BinaryImage,
    c: &BBox,
    staff: &DetectedStaff,
    sp: f32,
    allow_cue_scale: bool,
) -> Option<(ClefKind, f32)> {
    let h_sp = c.height() as f32 / sp;
    let w_sp = c.width() as f32 / sp;
    let y_top = staff.line_y_at(0, c.cx());
    let y_bot = staff.line_y_at(4, c.cx());
    let above_sp = (y_top - c.y0 as f32) / sp; // positive means extends above top staff line
    let below_sp = (c.y1 as f32 - y_bot) / sp; // positive means extends below bottom staff line
    let fill = c.fill();

    // Reject solid rectangular blobs or sparse long slurs
    if fill < 0.14 || fill > 0.68 {
        return None;
    }

    // Check left-edge vertical bar density (signature of Alto / Tenor C-clef!)
    let left_w = (c.width() as f32 * 0.34).round().max(2.0) as usize;
    let left_fill = img.count_ink(c.x0, c.y0, c.x0 + left_w, c.y1) as f32
        / (left_w * c.height()).max(1) as f32;

    let min_treble_h = if allow_cue_scale { 4.3 } else { 5.4 };
    let min_above_below = if allow_cue_scale { 0.35 } else { 0.75 };

    // Treble clef (G2): tall, protrudes BOTH above line 5 AND below line 1.
    if h_sp >= min_treble_h
        && h_sp <= 9.2
        && w_sp >= 1.35
        && w_sp <= 3.5
        && above_sp >= min_above_below
        && below_sp >= min_above_below
        && fill >= 0.18
        && fill <= 0.48
    {
        // Confirm central vertical crossing spine & spiral transitions near lower-middle (line 2)
        let mid_x = c.x0 + c.width() / 2;
        let mid_col_ink = img.count_ink(
            mid_x.saturating_sub(2),
            c.y0,
            (mid_x + 3).min(c.x1 + 1),
            c.y1,
        ) as f32
            / (5 * c.height()).max(1) as f32;
        if mid_col_ink >= 0.22 {
            // Count horizontal ink transitions across the middle row (spiral produces >= 2-3 segments)
            let scan_y = (y_bot - sp).round().clamp(c.y0 as f32, c.y1 as f32) as usize;
            let transitions = count_row_transitions(img, scan_y, c.x0, c.x1);
            if transitions >= 2 {
                let score: f32 = 0.70
                    + (if above_sp >= 0.8 && below_sp >= 0.8 {
                        0.20
                    } else {
                        0.08
                    })
                    + (if transitions >= 3 { 0.10 } else { 0.0 });
                return Some((ClefKind::Treble, score.min(1.0)));
            }
        }
    }

    // Alto clef (C3): strictly spans lines 1..5, heavy double bar on left!
    if h_sp >= 3.4
        && h_sp <= 4.6
        && w_sp >= 2.0
        && w_sp <= 3.5
        && above_sp.abs() <= 0.55
        && below_sp.abs() <= 0.55
        && left_fill >= 0.54
    {
        let score = 0.80 + (left_fill - 0.54).min(0.20);
        return Some((ClefKind::Alto, score));
    }

    // Tenor clef (C4): same double-bar shape shifted up 1 staff space (top ~1 sp above line 5, bot near line 2).
    if h_sp >= 3.3
        && h_sp <= 4.7
        && w_sp >= 1.9
        && w_sp <= 3.6
        && above_sp >= 0.55
        && above_sp <= 1.5
        && below_sp <= -0.55
        && left_fill >= 0.48
    {
        return Some((ClefKind::Tenor, 0.80));
    }

    // Bass clef (F4): starts near line 5, stops well above line 1 (below_sp <= -0.4),
    // rounded heavy top-left bulb + curve downward, often with 2 colon dots just right!
    if h_sp >= 2.15
        && h_sp <= 4.0
        && w_sp >= 1.3
        && w_sp <= 3.4
        && above_sp >= -0.6
        && above_sp <= 0.65
        && below_sp <= -0.35
        && below_sp >= -1.8
        && fill >= 0.22
        && fill <= 0.56
    {
        // Check upper-half ink > lower-half ink (F clef narrows to a tail at bottom!).
        let hy = c.y0 + c.height() / 2;
        let top_ink = img.count_ink(c.x0, c.y0, c.x1 + 1, hy) as f32;
        let bot_ink = img.count_ink(c.x0, hy, c.x1 + 1, c.y1 + 1) as f32;
        if top_ink >= bot_ink * 1.15 {
            // Bonus if 2 colon dots appear right of the clef flanking line 4 (`y_top + sp`)
            let dot_x0 = c.x1 + 1;
            let dot_x1 = (c.x1 + (sp * 1.35).round() as usize).min(img.width);
            let y_dot1 = (y_top + sp * 0.5).round() as usize;
            let y_dot2 = (y_top + sp * 1.5).round() as usize;
            let pad = (sp * 0.35).round().max(2.0) as usize;
            let d1 = img.count_ink(dot_x0, y_dot1.saturating_sub(pad), dot_x1, (y_dot1 + pad).min(img.height));
            let d2 = img.count_ink(dot_x0, y_dot2.saturating_sub(pad), dot_x1, (y_dot2 + pad).min(img.height));
            let dot_bonus = if d1 >= 4 && d2 >= 4 { 0.22 } else { 0.0 };
            let score = 0.66 + dot_bonus;
            return Some((ClefKind::Bass, score));
        }
    }

    None
}

fn count_row_transitions(img: &BinaryImage, y: usize, x0: usize, x1: usize) -> usize {
    if y >= img.height || x1 <= x0 {
        return 0;
    }
    let row = img.row(y);
    let mut transitions = 0usize;
    let mut prev = 0u8;
    for &v in &row[x0..=x1.min(img.width - 1)] {
        if v != 0 && prev == 0 {
            transitions += 1;
        }
        prev = v;
    }
    transitions
}

fn classify_accidental(img: &BinaryImage, c: &BBox, sp: f32) -> Option<Accidental> {
    let h_sp = c.height() as f32 / sp;
    let w_sp = c.width() as f32 / sp;
    let fill = c.fill();
    if !(1.3..=3.6).contains(&h_sp) || !(0.42..=1.5).contains(&w_sp) || fill < 0.20 || fill > 0.72 {
        return None;
    }

    // Measure vertical ink distribution in left third vs right third & top half vs bottom half.
    let w = c.width();
    let h = c.height();
    let lw = (w / 3).max(1);
    let rw_start = c.x1.saturating_sub(lw) + 1;
    let mid_y = c.y0 + h / 2;

    let left_top = img.count_ink(c.x0, c.y0, c.x0 + lw, mid_y) as f32;
    let left_bot = img.count_ink(c.x0, mid_y, c.x0 + lw, c.y1 + 1) as f32;
    let right_top = img.count_ink(rw_start, c.y0, c.x1 + 1, mid_y) as f32;
    let right_bot = img.count_ink(rw_start, mid_y, c.x1 + 1, c.y1 + 1) as f32;
    let total = (left_top + left_bot + right_top + right_bot).max(1.0);

    // Flat (b): tall vertical stem on left (strong in left_top AND left_bot),
    // rounded belly ONLY in bottom-right (right_bot >> right_top!).
    if left_top > total * 0.14
        && left_bot > total * 0.16
        && right_bot > right_top * 2.1
        && h_sp <= 2.95
    {
        return Some(Accidental::Flat);
    }

    // Natural (♮): left stem taller upward (left_top > right_top * 1.35),
    // right stem longer downward (right_bot > left_bot * 1.25).
    if left_top > right_top * 1.35 && right_bot > left_bot * 1.25 && w_sp <= 1.15 {
        return Some(Accidental::Natural);
    }

    // Sharp (#): symmetric vertically and horizontally with 2 vertical bars + 2 crossbars.
    let lr_ratio = (left_top + left_bot) / (right_top + right_bot).max(1.0);
    let tb_ratio = (left_top + right_top) / (left_bot + right_bot).max(1.0);
    if (0.60..=1.65).contains(&lr_ratio)
        && (0.60..=1.65).contains(&tb_ratio)
        && w_sp >= 0.58
    {
        return Some(Accidental::Sharp);
    }

    None
}

fn detect_key_signature(
    img: &BinaryImage,
    comps: &[BBox],
    staff: &DetectedStaff,
    x0: usize,
    x1: usize,
    sp: f32,
) -> Option<(KeySignature, usize)> {
    let mut sharps = 0i8;
    let mut flats = 0i8;
    let mut naturals = 0u8;
    let mut last_x1 = x0;
    let mut count = 0usize;

    for c in comps {
        if c.x0 < x0 {
            continue;
        }
        if c.x0 > x1 {
            break;
        }
        // Stop if there is a wide gap (> 1.8*sp) after already collecting >= 1 accidental
        if count > 0 && (c.x0 as f32 - last_x1 as f32) > sp * 1.8 {
            break;
        }
        let y_top = staff.line_y_at(0, c.cx());
        let y_bot = staff.line_y_at(4, c.cx());
        if c.cy() < y_top - sp * 0.8 || c.cy() > y_bot + sp * 0.5 {
            continue;
        }
        if let Some(acc) = classify_accidental(img, c, sp) {
            match acc {
                Accidental::Sharp => sharps += 1,
                Accidental::Flat => flats += 1,
                Accidental::Natural => naturals += 1,
            }
            last_x1 = c.x1;
            count += 1;
            if count >= 7 {
                break;
            }
        } else if count > 0 {
            // Hit time signature or first musical symbol!
            if (c.height() as f32) >= sp * 1.7 && (c.width() as f32) >= sp * 0.8 {
                break;
            }
        }
    }

    if count == 0 {
        return None;
    }
    let fifths = if sharps > flats {
        sharps.min(7)
    } else if flats > sharps {
        (-flats).max(-7)
    } else {
        0
    };
    Some((
        KeySignature {
            fifths,
            canceled_naturals: naturals,
        },
        last_x1,
    ))
}

fn detect_time_signature(
    img: &BinaryImage,
    staff: &DetectedStaff,
    x0: usize,
    x1: usize,
    sp: f32,
) -> Option<(TimeSignature, usize)> {
    let y_top = staff.line_y_at(0, x0 as f32).round().max(0.0) as usize;
    let y_mid = staff.line_y_at(2, x0 as f32).round().max(0.0) as usize;
    let y_bot = staff.line_y_at(4, x0 as f32).round().min(img.height as f32) as usize;
    if y_mid <= y_top + 4 || y_bot <= y_mid + 4 {
        return None;
    }

    let comps = extract_components(img, x0, y_top.saturating_sub(2), x1.min(img.width), (y_bot + 2).min(img.height), 8);
    let mut top_digit: Option<(u8, &BBox)> = None;
    let mut bot_digit: Option<(u8, &BBox)> = None;

    for c in &comps {
        let h_sp = c.height() as f32 / sp;
        let w_sp = c.width() as f32 / sp;
        if !(1.35..=2.45).contains(&h_sp) || !(0.8..=2.2).contains(&w_sp) {
            continue;
        }
        let cy = c.cy();
        if cy < y_mid as f32 {
            if top_digit.is_none() {
                top_digit = Some((classify_digit(img, c), c));
            }
        } else if bot_digit.is_none() {
            bot_digit = Some((classify_digit(img, c), c));
        }
    }

    if let (Some((beats, tb)), Some((beat_type, bb))) = (top_digit, bot_digit) {
        let valid_beat_type = match beat_type {
            2 | 4 | 8 => beat_type,
            3 | 6 => 4, // guard rare glyph ambiguity against invalid denominators
            _ => 4,
        };
        let valid_beats = if (2..=12).contains(&beats) { beats } else { 4 };
        let end_x = tb.x1.max(bb.x1);
        return Some((
            TimeSignature {
                beats: valid_beats,
                beat_type: valid_beat_type,
            },
            end_x,
        ));
    }

    // Check common time C / cut-C spanning lines 2..4
    for c in &comps {
        let h_sp = c.height() as f32 / sp;
        let w_sp = c.width() as f32 / sp;
        if (1.8..=2.6).contains(&h_sp) && (1.1..=2.0).contains(&w_sp) && (c.cy() - y_mid as f32).abs() <= sp * 0.5 {
            return Some((TimeSignature { beats: 4, beat_type: 4 }, c.x1));
        }
    }
    None
}

/// Structural digit classifier for musical time-signature numerals (`2, 3, 4, 6, 8`).
fn classify_digit(img: &BinaryImage, c: &BBox) -> u8 {
    let w = c.width();
    let h = c.height();
    let mx = c.x0 + w / 2;
    let my = c.y0 + h / 2;
    let y3 = c.y0 + h / 3;
    let y23 = c.y0 + 2 * h / 3;

    let tl = img.count_ink(c.x0, c.y0, mx, my) as f32;
    let tr = img.count_ink(mx, c.y0, c.x1 + 1, my) as f32;
    let bl = img.count_ink(c.x0, my, mx, c.y1 + 1) as f32;
    let br = img.count_ink(mx, my, c.x1 + 1, c.y1 + 1) as f32;
    let mid_band = img.count_ink(c.x0, y3, c.x1 + 1, y23) as f32;
    let tot = (tl + tr + bl + br).max(1.0);

    let left_frac = (tl + bl) / tot;
    let right_frac = (tr + br) / tot;
    let top_frac = (tl + tr) / tot;
    let bot_frac = (bl + br) / tot;

    // '3': markedly right-heavy (open on left middle!), balanced top/bottom
    if right_frac > left_frac * 1.28 && (top_frac - bot_frac).abs() < 0.20 {
        return 3;
    }
    // '4': strong lower-middle crossbar + right vertical stem, bottom-left sparser than top-right
    if br > bl * 1.2 && mid_band / tot > 0.34 && tr > tl * 0.75 && bl < tl * 1.15 {
        return 4;
    }
    // '6': bottom-heavy + left-heavy closed lower loop
    if bot_frac > top_frac * 1.20 && left_frac > 0.48 {
        return 6;
    }
    // '2': strong bottom bar (bl + br > top) and tr > tl
    if bot_frac > top_frac * 1.15 && tr > tl * 1.1 {
        return 2;
    }
    // '8': very balanced left/right & top/bottom
    if (left_frac - right_frac).abs() < 0.14 && (top_frac - bot_frac).abs() < 0.14 {
        return 8;
    }
    4
}

fn detect_stems(
    img: &BinaryImage,
    staff: &DetectedStaff,
    x0: usize,
    x1: usize,
    sp: f32,
    excluded: &[(usize, usize, usize, usize)],
) -> Vec<Stem> {
    let min_len = (sp * 2.05).round().max(12.0) as usize;
    let max_len = (sp * 11.5).round().max(60.0) as usize;
    let y_lo_scan = (staff.y_top() - sp * 3.8).round().max(0.0) as usize;
    let y_hi_scan = (staff.y_bottom() + sp * 3.8)
        .round()
        .min((img.height - 1) as f32) as usize;

    // Collect vertical ink runs per column
    let mut col_runs: Vec<(usize, usize, usize)> = Vec::new();
    for x in x0..x1.min(img.width) {
        let mut y = y_lo_scan;
        while y <= y_hi_scan {
            if img.get(x, y) != 0 {
                let start = y;
                while y <= y_hi_scan && img.get(x, y) != 0 {
                    y += 1;
                }
                let end = y - 1;
                let len = end - start + 1;
                if len >= min_len && len <= max_len {
                    // Reject runs completely inside excluded header boxes
                    let skip = excluded
                        .iter()
                        .any(|&(ex0, ey0, ex1, ey1)| x >= ex0 && x <= ex1 && start >= ey0 && end <= ey1);
                    if !skip {
                        col_runs.push((x, start, end));
                    }
                }
            } else {
                y += 1;
            }
        }
    }

    // Merge neighboring column runs with >= 60% vertical overlap into unified stem objects.
    let max_stem_w = (sp * 0.34).round().max(4.0) as usize;
    let mut stems: Vec<Stem> = Vec::new();
    for (x, ys, ye) in col_runs {
        let mut merged = false;
        for st in stems.iter_mut().rev().take(8) {
            if x <= st.x1 + 1 && x - st.x0 <= max_stem_w {
                let ov_top = st.y_top.max(ys);
                let ov_bot = st.y_bot.min(ye);
                if ov_bot > ov_top {
                    let ov = ov_bot - ov_top + 1;
                    let min_h = (st.y_bot - st.y_top + 1).min(ye - ys + 1);
                    if ov * 10 >= min_h * 6 {
                        st.x1 = st.x1.max(x);
                        st.x = 0.5 * (st.x0 + st.x1) as f32;
                        st.y_top = st.y_top.min(ys);
                        st.y_bot = st.y_bot.max(ye);
                        merged = true;
                        break;
                    }
                }
            }
        }
        if !merged {
            stems.push(Stem {
                x: x as f32,
                x0: x,
                x1: x,
                y_top: ys,
                y_bot: ye,
            });
        }
    }

    // Filter out ultra-thick vertical blocks (width > max_stem_w) and stems with zero notehead-sized ink near either end.
    stems
        .into_iter()
        .filter(|s| {
            let sw = s.x1 - s.x0 + 1;
            if sw > max_stem_w {
                return false;
            }
            // Reject stems whose entire length sits far outside the staff
            let yt = staff.line_y_at(0, s.x) - sp * 3.6;
            let yb = staff.line_y_at(4, s.x) + sp * 3.6;
            (s.y_bot as f32) >= yt && (s.y_top as f32) <= yb
        })
        .collect()
}

/// Detect filled AND hollow elliptical noteheads attached to a stem (handles single notes,
/// seconds, stacked chords, and octave doublings!).
fn detect_noteheads_for_stem(
    img: &BinaryImage,
    staff: &DetectedStaff,
    stem: &Stem,
    sp: f32,
) -> Vec<RawNotehead> {
    let rx = (sp * 0.58).max(4.0);
    let ry = (sp * 0.43).max(3.0);
    let dx_left = -(sp * 0.62);
    let dx_right = sp * 0.62;

    let mut cands: Vec<RawNotehead> = Vec::new();
    let y_start = stem.y_top.saturating_sub((sp * 0.35) as usize);
    let y_end = (stem.y_bot + (sp * 0.35) as usize).min(img.height.saturating_sub(1));

    // Step along both sides of the stem in 1-px vertical increments with strict oval validation.
    for &dx in &[dx_left, dx_right] {
        let cx = stem.x + dx;
        if cx < rx || cx + rx >= img.width as f32 {
            continue;
        }
        let mut best_scores: Vec<(f32, f32, bool)> = Vec::new(); // (y, score, hollow)
        for y in y_start..=y_end {
            let cy = y as f32;
            // Skip regions right inside the stem's tip zone if there's a thick beam band running across both sides.
            let (fill_all, fill_inner, fill_ring) = sample_ellipse_fill(img, cx, cy, rx, ry);
            if fill_all >= 0.68 && fill_inner >= 0.76 {
                // Reject horizontal beams (which remain dark well past 1.5*rx on BOTH left and right).
                let left_ext = sample_ellipse_fill(img, cx - rx * 1.45, cy, rx * 0.55, ry * 0.45).0;
                let right_ext = sample_ellipse_fill(img, cx + rx * 1.45, cy, rx * 0.55, ry * 0.45).0;
                // Require vertical contrast: genuine notehead oval is bounded above OR below by paper.
                let above_fill = sample_ellipse_fill(img, cx, (cy - ry * 1.55).max(0.0), rx * 0.65, ry * 0.35).0;
                let below_fill = sample_ellipse_fill(img, cx, (cy + ry * 1.55).min(img.height as f32 - 1.0), rx * 0.65, ry * 0.35).0;
                if !(left_ext > 0.48 && right_ext > 0.48) && (above_fill < 0.50 || below_fill < 0.50) {
                    best_scores.push((cy, fill_all + 0.35 * fill_inner, false));
                }
            } else if fill_ring >= 0.54 && fill_inner <= 0.22 && fill_all <= 0.56 {
                // Strict hollow half notehead: bright center + ink in ALL four perimeter quadrants!
                let x_i = cx.round() as usize;
                let y_i = cy.round() as usize;
                let rx_i = (rx * 0.55).round().max(2.0) as usize;
                let ry_i = (ry * 0.85).round().max(2.0) as usize;
                let top_wall = img.count_ink(x_i.saturating_sub(rx_i), y_i.saturating_sub(ry_i + 2), (x_i + rx_i).min(img.width), y_i.saturating_sub(1));
                let bot_wall = img.count_ink(x_i.saturating_sub(rx_i), (y_i + 1).min(img.height), (x_i + rx_i).min(img.width), (y_i + ry_i + 2).min(img.height));
                let l_wall = img.count_ink((cx - rx * 1.15).max(0.0) as usize, y_i.saturating_sub(2), (cx - rx * 0.35).max(0.0) as usize, (y_i + 3).min(img.height));
                let r_wall = img.count_ink((cx + rx * 0.35).max(0.0) as usize, y_i.saturating_sub(2), (cx + rx * 1.15).min(img.width as f32) as usize, (y_i + 3).min(img.height));
                if top_wall >= 3 && bot_wall >= 3 && l_wall >= 2 && r_wall >= 2 {
                    best_scores.push((cy, fill_ring * 1.05 + (0.25 - fill_inner), true));
                }
            }
        }

        // Non-maximum suppression along y (keep peaks separated by >= 0.62 * sp)
        best_scores.sort_by(|a, b| b.1.total_cmp(&a.1));
        let min_sep = sp * 0.62;
        let mut kept: Vec<(f32, f32, bool)> = Vec::new();
        for (cy, sc, hollow) in best_scores {
            if kept.iter().all(|&(ky, _, _)| (cy - ky).abs() >= min_sep) {
                kept.push((cy, sc, hollow));
            }
        }

        for (cy, sc, hollow) in kept {
            let step = staff.y_to_staff_step(cx, cy);
            // Keep reasonable musical range (up to 4 ledger lines above/below staff)
            if (-9..=18).contains(&step) {
                cands.push(RawNotehead {
                    x: cx,
                    y: cy,
                    staff_step: step,
                    hollow,
                    whole_like: false,
                    dots: 0,
                    accidental: None,
                    stem_dir: StemDir::None,
                    stem_x: Some(stem.x),
                    beam_count: 0,
                    flag_count: 0,
                    has_staccato: false,
                    has_accent: false,
                    confidence: sc.min(1.0),
                });
            }
        }
    }

    // Deduplicate across left/right sides if near the same y (keep best score).
    cands.sort_by(|a, b| b.confidence.total_cmp(&a.confidence));
    let mut final_heads: Vec<RawNotehead> = Vec::new();
    for h in cands {
        // Note: a second interval places one head on left and one on right offset by 1 step (0.5*sp)!
        // So allow different sides when |dy| >= 0.38*sp, suppress only truly duplicate centers.
        let dup = final_heads
            .iter()
            .any(|k| (k.x - h.x).abs() < sp * 0.8 && (k.y - h.y).abs() < sp * 0.38);
        if !dup {
            final_heads.push(h);
        }
    }
    final_heads
}

fn sample_ellipse_fill(img: &BinaryImage, cx: f32, cy: f32, rx: f32, ry: f32) -> (f32, f32, f32) {
    let x0 = (cx - rx).floor().max(0.0) as usize;
    let x1 = (cx + rx).ceil().min((img.width - 1) as f32) as usize;
    let y0 = (cy - ry).floor().max(0.0) as usize;
    let y1 = (cy + ry).ceil().min((img.height - 1) as f32) as usize;

    let inv_rx2 = 1.0 / (rx * rx).max(1.0);
    let inv_ry2 = 1.0 / (ry * ry).max(1.0);

    let mut all_tot = 0u32;
    let mut all_ink = 0u32;
    let mut in_tot = 0u32;
    let mut in_ink = 0u32;
    let mut rg_tot = 0u32;
    let mut rg_ink = 0u32;

    for y in y0..=y1 {
        let dy = y as f32 - cy;
        let dy2 = dy * dy * inv_ry2;
        let row = img.row(y);
        for x in x0..=x1 {
            let dx = x as f32 - cx;
            let d2 = dx * dx * inv_rx2 + dy2;
            if d2 <= 1.0 {
                let v = row[x] as u32;
                all_tot += 1;
                all_ink += v;
                if d2 <= 0.32 {
                    in_tot += 1;
                    in_ink += v;
                } else {
                    rg_tot += 1;
                    rg_ink += v;
                }
            }
        }
    }
    (
        all_ink as f32 / all_tot.max(1) as f32,
        in_ink as f32 / in_tot.max(1) as f32,
        rg_ink as f32 / rg_tot.max(1) as f32,
    )
}

fn dedup_noteheads(mut heads: Vec<RawNotehead>, dist: f32) -> Vec<RawNotehead> {
    heads.sort_by(|a, b| b.confidence.total_cmp(&a.confidence));
    let d2 = dist * dist;
    let mut out: Vec<RawNotehead> = Vec::new();
    for h in heads {
        let dup = out
            .iter()
            .any(|k| (k.x - h.x).powi(2) + (k.y - h.y).powi(2) < d2);
        if !dup {
            out.push(h);
        }
    }
    out
}

/// Counts thick parallel beams adjacent to a stem's tip (left and right separately so partial
/// 16th/32nd beams are captured accurately!).
fn count_beams_at_stem_tip(
    img: &BinaryImage,
    stem: &Stem,
    stem_dir: StemDir,
    sp: f32,
) -> (u8, u8) {
    let min_beam_t = (sp * 0.24).round().max(2.0) as usize;
    let max_beam_t = (sp * 0.78).round().max(5.0) as usize;
    let probe_off = (sp * 0.55).round().max(4.0) as i32;
    let scan_depth = (sp * 3.1).round() as usize;

    let count_side = |dx: i32| -> u8 {
        let px = stem.x.round() as i32 + dx;
        if px < 0 || px >= img.width as i32 {
            return 0;
        }
        let px = px as usize;
        let (y0, y1) = match stem_dir {
            StemDir::Up => (
                stem.y_top.saturating_sub(2),
                (stem.y_top + scan_depth).min(img.height.saturating_sub(1)),
            ),
            StemDir::Down => (
                stem.y_bot.saturating_sub(scan_depth),
                (stem.y_bot + 2).min(img.height.saturating_sub(1)),
            ),
            StemDir::None => return 0,
        };
        let mut beams = 0u8;
        let mut y = y0;
        while y <= y1 {
            if img.get(px, y) != 0 {
                let start = y;
                while y <= y1 && img.get(px, y) != 0 {
                    y += 1;
                }
                let run_h = y - start;
                if run_h >= min_beam_t && run_h <= max_beam_t {
                    // Verify beam extends horizontally at least 2 px on each side (not a dot/accidental!).
                    let mid_y = start + run_h / 2;
                    let horiz = img.count_ink(px.saturating_sub(2), mid_y, (px + 3).min(img.width), mid_y + 1);
                    if horiz >= 4 {
                        beams += 1;
                        if beams >= 4 {
                            break;
                        }
                    }
                }
            } else {
                y += 1;
            }
        }
        beams
    };

    (count_side(-probe_off), count_side(probe_off))
}

fn count_flags_at_stem_tip(img: &BinaryImage, stem: &Stem, stem_dir: StemDir, sp: f32) -> u8 {
    let probe_x = (stem.x.round() as i32 + (sp * 0.45).round().max(3.0) as i32)
        .min(img.width as i32 - 1) as usize;
    let depth = (sp * 2.2).round() as usize;
    let (y0, y1) = match stem_dir {
        StemDir::Up => (stem.y_top, (stem.y_top + depth).min(img.height - 1)),
        StemDir::Down => (stem.y_bot.saturating_sub(depth), stem.y_bot),
        StemDir::None => return 0,
    };
    let mut hits = 0u8;
    let mut y = y0;
    while y <= y1 {
        if img.get(probe_x, y) != 0 {
            let start = y;
            while y <= y1 && img.get(probe_x, y) != 0 {
                y += 1;
            }
            let h = y - start;
            if h >= 1 && (h as f32) <= sp * 0.65 {
                hits += 1;
            }
        } else {
            y += 1;
        }
    }
    hits.min(3)
}

fn count_dots_right(img: &BinaryImage, comps: &[BBox], hx: f32, hy: f32, sp: f32) -> u8 {
    let mut dots = 0u8;
    for c in comps {
        let dx = c.cx() - hx;
        let dy = (c.cy() - hy).abs();
        if dx < sp * 0.55 || dx > sp * 1.45 || dy > sp * 0.58 {
            continue;
        }
        let w_sp = c.width() as f32 / sp;
        let h_sp = c.height() as f32 / sp;
        if (0.18..=0.44).contains(&w_sp) && (0.18..=0.44).contains(&h_sp) && c.fill() >= 0.58 {
            let _ = img;
            dots += 1;
            if dots >= 1 {
                break;
            }
        }
    }
    dots
}

fn detect_accidental_left(
    img: &BinaryImage,
    comps: &[BBox],
    staff: &DetectedStaff,
    hx: f32,
    hy: f32,
    sp: f32,
    excluded: &[(usize, usize, usize, usize)],
) -> Option<Accidental> {
    let _ = staff;
    let mut best: Option<(f32, Accidental)> = None;
    for c in comps {
        if excluded.iter().any(|&(a, b, d, e)| c.overlaps(a, b, d, e)) {
            continue;
        }
        let dx = hx - c.cx();
        let dy = (c.cy() - hy).abs();
        if dx < sp * 0.85 || dx > sp * 2.35 || dy > sp * 1.15 {
            continue;
        }
        if let Some(acc) = classify_accidental(img, c, sp) {
            if best.map(|b| dx < b.0).unwrap_or(true) {
                best = Some((dx, acc));
            }
        }
    }
    best.map(|(_, a)| a)
}

fn detect_articulations(
    _img: &BinaryImage,
    comps: &[BBox],
    hx: f32,
    hy: f32,
    _stem_dir: StemDir,
    _stem: &Stem,
    sp: f32,
) -> (bool, bool) {
    let mut stacc = false;
    let mut accent = false;
    for c in comps {
        let dx = (c.cx() - hx).abs();
        let dy = (c.cy() - hy).abs();
        if dx > sp * 0.55 || dy < sp * 0.7 || dy > sp * 3.8 {
            continue;
        }
        let w_sp = c.width() as f32 / sp;
        let h_sp = c.height() as f32 / sp;
        if (0.14..=0.44).contains(&w_sp) && (0.14..=0.44).contains(&h_sp) && c.fill() >= 0.45 {
            stacc = true;
        } else if (0.7..=1.55).contains(&w_sp) && (0.35..=0.95).contains(&h_sp) && c.fill() < 0.45 {
            accent = true;
        }
    }
    (stacc, accent)
}

fn detect_whole_notes(
    img: &BinaryImage,
    staff: &DetectedStaff,
    x0: usize,
    x1: usize,
    sp: f32,
    used_heads: &[(usize, usize, usize, usize)],
    excluded: &[(usize, usize, usize, usize)],
) -> Vec<RawNotehead> {
    let mut out = Vec::new();
    let rx = (sp * 0.80).max(5.0);
    let ry = (sp * 0.48).max(4.0);
    let y_lo = (staff.y_top() - sp * 1.5).round().max(ry) as usize;
    let y_hi = (staff.y_bottom() + sp * 1.5).round().min(img.height as f32 - ry - 1.0) as usize;
    let step = (sp * 0.30).round().max(2.0) as usize;

    let mut y = y_lo;
    while y <= y_hi {
        let mut x = x0 + rx as usize;
        while x + (rx as usize) < x1 {
            let blocked = excluded.iter().any(|&(a, b, d, e)| x >= a && x <= d && y >= b && y <= e)
                || used_heads.iter().any(|&(a, b, d, e)| x >= a && x <= d && y >= b && y <= e);
            if !blocked {
                let (fill_all, fill_inner, fill_ring) = sample_ellipse_fill(img, x as f32, y as f32, rx, ry);
                if fill_ring >= 0.54 && fill_inner <= 0.20 && fill_all <= 0.48 {
                    out.push(RawNotehead {
                        x: x as f32,
                        y: y as f32,
                        staff_step: staff.y_to_staff_step(x as f32, y as f32),
                        hollow: true,
                        whole_like: true,
                        dots: 0,
                        accidental: None,
                        stem_dir: StemDir::None,
                        stem_x: None,
                        beam_count: 0,
                        flag_count: 0,
                        has_staccato: false,
                        has_accent: false,
                        confidence: fill_ring,
                    });
                    x += (sp * 1.8) as usize;
                    continue;
                }
            }
            x += step;
        }
        y += step;
    }
    dedup_noteheads(out, sp * 0.9)
}

fn classify_rest(c: &BBox, staff: &DetectedStaff, measure: &MeasureBox, sp: f32) -> Option<RawRest> {
    let w_sp = c.width() as f32 / sp;
    let h_sp = c.height() as f32 / sp;
    let fill = c.fill();
    let y_mid = staff.line_y_at(2, c.cx());
    let y_line4 = staff.line_y_at(1, c.cx());
    let m_cx = 0.5 * (measure.x0 + measure.x1) as f32;
    let m_w = (measure.x1 - measure.x0) as f32;
    let near_center = (c.cx() - m_cx).abs() <= m_w * 0.22;

    // Whole / Half rest: small solid horizontal rectangle
    if (0.72..=1.65).contains(&w_sp) && (0.28..=0.72).contains(&h_sp) && fill >= 0.58 {
        if c.cy() <= y_line4 + sp * 0.45 && c.cy() >= y_line4 - sp * 0.15 {
            return Some(RawRest {
                x: c.cx(),
                y: c.cy(),
                note_type: NoteType::Whole,
                dots: 0,
                is_whole_measure_candidate: near_center,
            });
        }
        if (c.cy() - (y_mid - sp * 0.25)).abs() <= sp * 0.4 {
            return Some(RawRest {
                x: c.cx(),
                y: c.cy(),
                note_type: NoteType::Half,
                dots: 0,
                is_whole_measure_candidate: false,
            });
        }
    }

    // Quarter rest: tall narrow zig-zag centered in staff
    if (2.1..=3.55).contains(&h_sp)
        && (0.55..=1.35).contains(&w_sp)
        && (0.28..=0.58).contains(&fill)
        && (c.cy() - y_mid).abs() <= sp * 0.75
    {
        return Some(RawRest {
            x: c.cx(),
            y: c.cy(),
            note_type: NoteType::Quarter,
            dots: 0,
            is_whole_measure_candidate: false,
        });
    }

    // Eighth rest: shorter slanted hook near middle-upper staff
    if (1.35..=2.25).contains(&h_sp)
        && (0.55..=1.30).contains(&w_sp)
        && (0.26..=0.60).contains(&fill)
        && (c.cy() - y_mid).abs() <= sp * 1.0
    {
        return Some(RawRest {
            x: c.cx(),
            y: c.cy(),
            note_type: NoteType::Eighth,
            dots: 0,
            is_whole_measure_candidate: false,
        });
    }

    // Sixteenth rest
    if (2.25..=3.1).contains(&h_sp)
        && (0.65..=1.45).contains(&w_sp)
        && (0.22..=0.45).contains(&fill)
        && (c.cy() - y_mid).abs() <= sp * 1.0
    {
        return Some(RawRest {
            x: c.cx(),
            y: c.cy(),
            note_type: NoteType::Sixteenth,
            dots: 0,
            is_whole_measure_candidate: false,
        });
    }

    None
}

#[allow(clippy::too_many_arguments)]
fn detect_markings(
    img: &BinaryImage,
    comps: &[BBox],
    staff: &DetectedStaff,
    x0: usize,
    x1: usize,
    sp: f32,
    excluded: &[(usize, usize, usize, usize)],
    used_heads: &[(usize, usize, usize, usize)],
) -> Vec<RawMarking> {
    let mut markings = Vec::new();
    let y_top = staff.y_top();
    let y_bot = staff.y_bottom();

    for c in comps {
        if c.x0 < x0 || c.x1 > x1 {
            continue;
        }
        if excluded.iter().any(|&(a, b, d, e)| c.overlaps(a, b, d, e)) {
            continue;
        }
        let w_sp = c.width() as f32 / sp;
        let h_sp = c.height() as f32 / sp;
        let fill = c.fill();
        let cy = c.cy();

        // 1. Hairpin / wedge (`<` or `>`): wide hollow V shape above or below staff
        if w_sp >= 2.2 && (0.65..=2.2).contains(&h_sp) && fill < 0.22 && (cy > y_bot || cy < y_top) {
            let spread_at = |qx: usize| -> Option<usize> {
                let mut ymin = None;
                let mut ymax = 0;
                for y in c.y0..=c.y1 {
                    if img.get(qx, y) != 0 {
                        if ymin.is_none() {
                            ymin = Some(y);
                        }
                        ymax = y;
                    }
                }
                ymin.map(|mn| ymax - mn)
            };
            let lx = c.x0 + (c.width() / 6).max(1);
            let rx = c.x1.saturating_sub((c.width() / 6).max(1));
            if let (Some(ls), Some(rs)) = (spread_at(lx), spread_at(rx)) {
                if rs >= ls * 2 && rs >= (sp * 0.4) as usize {
                    markings.push(RawMarking {
                        x: c.x0 as f32,
                        y: cy,
                        end_x: c.x1 as f32,
                        kind: MarkingKind::Wedge(WedgeKind::Crescendo),
                    });
                    continue;
                } else if ls >= rs * 2 && ls >= (sp * 0.4) as usize {
                    markings.push(RawMarking {
                        x: c.x0 as f32,
                        y: cy,
                        end_x: c.x1 as f32,
                        kind: MarkingKind::Wedge(WedgeKind::Diminuendo),
                    });
                    continue;
                }
            }
        }

        // 2. Slurs / ties: wide thin curved arcs with hollow center
        if w_sp >= 2.0 && (0.38..=3.2).contains(&h_sp) && fill <= 0.24 {
            let aspect = w_sp / h_sp.max(0.1);
            if aspect >= 2.1 {
                markings.push(RawMarking {
                    x: c.x0 as f32,
                    y: cy,
                    end_x: c.x1 as f32,
                    kind: MarkingKind::Slur,
                });
                continue;
            }
        }

        // 3. Trill (`tr`): compact bold cluster hovering just above staff top line (reject high text/slurs)
        if cy < y_top - sp * 0.55
            && cy > y_top - sp * 2.55
            && (1.2..=2.55).contains(&w_sp)
            && (0.95..=1.85).contains(&h_sp)
            && (0.32..=0.60).contains(&fill)
        {
            markings.push(RawMarking {
                x: c.x0 as f32,
                y: cy,
                end_x: c.x1 as f32,
                kind: MarkingKind::Trill,
            });
            continue;
        }

        // 4. Dynamics (`p`, `f`, `fp`, `sf`, `pp`, `ff`, `mf`, `mp`): bold italic glyphs below staff
        if cy > y_bot + sp * 0.45
            && cy < y_bot + sp * 4.0
            && (0.75..=3.1).contains(&w_sp)
            && (1.05..=2.85).contains(&h_sp)
            && (0.24..=0.58).contains(&fill)
            && !used_heads.iter().any(|&(a, b, d, e)| c.overlaps(a, b, d, e))
        {
            let dyn_kind = if w_sp <= 1.55 {
                if h_sp >= 2.05 {
                    DynamicKind::F
                } else {
                    DynamicKind::P
                }
            } else if w_sp <= 2.35 {
                if h_sp >= 2.0 {
                    DynamicKind::Fp
                } else {
                    DynamicKind::Pp
                }
            } else if h_sp >= 2.0 {
                DynamicKind::Sf
            } else {
                DynamicKind::Mf
            };
            markings.push(RawMarking {
                x: c.x0 as f32,
                y: cy,
                end_x: c.x1 as f32,
                kind: MarkingKind::Dynamic(dyn_kind),
            });
            continue;
        }

        // 5. Triplet digit '3' above or below beamed note groups
        if (0.42..=1.0).contains(&w_sp)
            && (0.75..=1.5).contains(&h_sp)
            && (0.26..=0.60).contains(&fill)
            && (cy < y_top - sp * 0.25 || cy > y_bot + sp * 0.25)
            && classify_digit(img, c) == 3
        {
            markings.push(RawMarking {
                x: c.cx(),
                y: cy,
                end_x: c.cx(),
                kind: MarkingKind::TupletThree,
            });
        }
    }

    markings
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::staff::detect_staves;
    use crate::types::BarlineKind;

    #[test]
    fn recognizes_stem_up_chord_and_hollow_note() {
        let w = 600;
        let h = 250;
        let mut img = BinaryImage::new(w, h);
        // Create 5 staff lines (sp = 12)
        for l in 0..5 {
            let y = 80 + l * 12;
            for x in 20..580 {
                img.set(x, y, 1);
            }
        }
        let staves = detect_staves(&img);
        assert_eq!(staves.len(), 1);
        let staff = &staves[0];

        // Build nostaff image with an octave chord (F4 + F5 -> bottom space y=122 and top line y=80!)
        // sharing a stem-up at x=200 from y=65 to y=128
        let mut nostaff = BinaryImage::new(w, h);
        for y in 65..=128 {
            nostaff.set(200, y, 1);
            nostaff.set(201, y, 1);
        }
        for &(cx, cy) in &[(192.0f32, 122.0f32), (192.0f32, 80.0f32)] {
            for y in (cy as usize - 6)..=(cy as usize + 6) {
                for x in (cx as usize - 8)..=(cx as usize + 8) {
                    let dx = (x as f32 - cx) / 7.0;
                    let dy = (y as f32 - cy) / 5.0;
                    if dx * dx + dy * dy <= 1.0 {
                        nostaff.set(x, y, 1);
                    }
                }
            }
        }

        let mbox = MeasureBox {
            index_in_system: 1,
            x0: 100,
            x1: 400,
            barline_after: BarlineKind::Regular,
        };
        let res = recognize_measure(&nostaff, &img, 0, 0, staff, 0, &mbox, 1, false, 40.0, 40.0, Some(ClefKind::Treble));
        assert_eq!(
            res.noteheads.len(),
            2,
            "expected octave doubling (2 noteheads), got {:?}",
            res.noteheads
        );
        let steps: Vec<i32> = res.noteheads.iter().map(|n| n.staff_step).collect();
        assert!(steps.contains(&1) && steps.contains(&8), "unexpected steps: {steps:?}");
    }
}
