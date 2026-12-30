use crate::image::BinaryImage;
use crate::staff::DetectedStaff;
use crate::types::BarlineKind;

#[derive(Debug, Clone)]
pub struct Barline {
    pub x: i32,
    pub x_end: i32,
    pub kind: BarlineKind,
    pub staff_coverage: f32,
}

#[derive(Debug, Clone)]
pub struct MeasureBox {
    pub index_in_system: usize,
    pub x0: i32,
    pub x1: i32,
    pub barline_after: BarlineKind,
}

#[derive(Debug, Clone)]
pub struct DetectedSystem {
    pub index: usize,
    pub staves: Vec<DetectedStaff>,
    /// Canonical vertical staff slot index (0..expected_staves) for each entry in `staves`.
    /// Prevents a missed staff on one system from shifting instrument assignments across pages!
    pub staff_slots: Vec<usize>,
    pub x_left: usize,
    pub x_right: usize,
    pub y_top: f32,
    pub y_bottom: f32,
    pub barlines: Vec<Barline>,
    pub measures: Vec<MeasureBox>,
}

/// Groups detected staves into systems and segments each system into measures via barlines.
pub fn segment_systems(img: &BinaryImage, staves: Vec<DetectedStaff>) -> Vec<DetectedSystem> {
    if staves.is_empty() {
        return Vec::new();
    }

    // Group staves into systems using BOTH:
    // 1. Left connecting barline continuity (strongest signal in chamber/orchestral scores:
    //    intra-system gaps have 100% continuous connecting barline; inter-system gaps break to < 0.45!)
    // 2. Fallback vertical gap ratio relative to the smaller adjacent interline spacing (for unbracketed scores).
    let mut is_break = vec![false; staves.len()];
    for i in 1..staves.len() {
        let prev = &staves[i - 1];
        let curr = &staves[i];
        let gap = curr.y_top() - prev.y_bottom();
        let min_sp = prev.interline.min(curr.interline).max(1.0);
        let left_conn = left_connecting_barline_ratio(img, prev, curr);

        // If connecting barline is present continuously across the gap, they belong to the same system
        // unless the gap is absurdly huge (> 18*sp).
        if left_conn >= 0.72 && gap < min_sp * 18.0 {
            is_break[i] = false;
        } else if left_conn < 0.55 && gap > min_sp * 5.0 {
            is_break[i] = true;
        } else if gap > min_sp * 9.0 {
            is_break[i] = true;
        }
    }

    let mut groups: Vec<Vec<DetectedStaff>> = Vec::new();
    let mut cur: Vec<DetectedStaff> = Vec::new();
    for (idx, st) in staves.into_iter().enumerate() {
        if idx > 0 && is_break[idx] {
            groups.push(cur);
            cur = Vec::new();
        }
        cur.push(st);
    }
    if !cur.is_empty() {
        groups.push(cur);
    }

    let mut systems: Vec<DetectedSystem> = groups
        .into_iter()
        .enumerate()
        .map(|(sys_idx, sys_staves)| build_system(img, sys_idx, sys_staves))
        .collect();
    align_system_staff_slots(&mut systems);
    systems
}

/// Aligns partial systems (where a faint/damaged staff was missed) onto the canonical vertical
/// slot indices of the page's full systems via interline-scale + vertical-gap monotonic DP.
fn align_system_staff_slots(systems: &mut [DetectedSystem]) {
    let mut counts: std::collections::HashMap<usize, usize> = std::collections::HashMap::new();
    for s in systems.iter() {
        *counts.entry(s.staves.len()).or_insert(0) += 1;
    }
    let Some((&expected_n, _)) = counts
        .iter()
        .max_by(|a, b| a.1.cmp(b.1).then_with(|| a.0.cmp(b.0)))
    else {
        return;
    };
    if expected_n <= 1 || systems.iter().all(|s| s.staves.len() == expected_n) {
        return;
    }

    // Build reference interline & vertical top-to-top gaps (in units of ref_sp[0]) across full systems.
    let mut ref_sp = vec![0.0f32; expected_n];
    let mut ref_y_sp = vec![0.0f32; expected_n];
    let mut full_cnt = 0.0f32;
    for s in systems.iter().filter(|s| s.staves.len() == expected_n) {
        let base_y = s.staves[0].y_top();
        let unit_sp = s.staves[0].interline.max(1.0);
        for (i, st) in s.staves.iter().enumerate() {
            ref_sp[i] += st.interline;
            ref_y_sp[i] += (st.y_top() - base_y) / unit_sp;
        }
        full_cnt += 1.0;
    }
    if full_cnt == 0.0 {
        return;
    }
    for i in 0..expected_n {
        ref_sp[i] /= full_cnt;
        ref_y_sp[i] /= full_cnt;
    }
    let ref_unit_sp = ref_sp[0].max(1.0);

    for sys in systems.iter_mut() {
        let m = sys.staves.len();
        if m == expected_n {
            sys.staff_slots = (0..m).collect();
            continue;
        }
        if m > expected_n || m == 0 {
            sys.staff_slots = (0..m).collect();
            continue;
        }
        // Monotonic DP mapping detected staff i -> canonical slot j (0 <= i < m, i <= j < expected_n)
        let inf = f32::INFINITY;
        let mut dp = vec![vec![inf; expected_n]; m];
        let mut prev = vec![vec![0usize; expected_n]; m];
        let scale_cost = |i: usize, j: usize| -> f32 {
            let r = sys.staves[i].interline / ref_sp[j].max(1.0);
            let sc = (r.ln().abs()) * 4.0;
            let brace_pen = if j + 1 < expected_n && ref_sp[j] > ref_sp[0] * 1.2 {
                if sys.staves[i].brace_to_next { -0.5 } else { 0.0 }
            } else {
                0.0
            };
            sc + brace_pen
        };
        let gap_cost = |i_prev: usize, i_cur: usize, j_prev: usize, j_cur: usize| -> f32 {
            // Invariant to missing top or bottom staff: normalize by reference top-staff interline.
            let obs_dy_sp = (sys.staves[i_cur].y_top() - sys.staves[i_prev].y_top()) / ref_unit_sp;
            let ref_dy_sp = (ref_y_sp[j_cur] - ref_y_sp[j_prev]).max(1.0);
            ((obs_dy_sp - ref_dy_sp).abs() / ref_dy_sp) * 3.0
        };

        for j in 0..expected_n {
            dp[0][j] = scale_cost(0, j);
        }
        for i in 1..m {
            for j in i..expected_n {
                let mut best = inf;
                let mut best_p = i - 1;
                for pj in (i - 1)..j {
                    let cand = dp[i - 1][pj] + scale_cost(i, j) + gap_cost(i - 1, i, pj, j);
                    if cand < best {
                        best = cand;
                        best_p = pj;
                    }
                }
                dp[i][j] = best;
                prev[i][j] = best_p;
            }
        }
        let (mut end_j, _) = (m - 1..expected_n)
            .map(|j| (j, dp[m - 1][j]))
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .unwrap_or((m - 1, 0.0));
        let mut slots = vec![0usize; m];
        for i in (0..m).rev() {
            slots[i] = end_j;
            if i > 0 {
                end_j = prev[i][end_j];
            }
        }
        sys.staff_slots = slots;
    }
}

/// Checks if a continuous vertical connecting barline spans the gap between two consecutive staves
/// near their left margin (`[x_left - 2.5*sp .. x_left + 1.5*sp]`).
fn left_connecting_barline_ratio(
    img: &BinaryImage,
    upper: &DetectedStaff,
    lower: &DetectedStaff,
) -> f32 {
    let sp = upper.interline.max(lower.interline).max(6.0);
    let anchor_x = upper.x_left.min(lower.x_left);
    let xa = anchor_x.saturating_sub((sp * 2.0).round() as usize);
    let xb = (anchor_x + (sp * 1.5).round() as usize).min(img.width);
    let y0 = (upper.y_bottom().round() as usize + (sp * 0.35).round() as usize).min(img.height);
    let y1 = (lower.y_top().round() as usize).saturating_sub((sp * 0.35).round() as usize);
    if y1 <= y0 + 6 || xb <= xa {
        return 0.0;
    }
    let span = (y1 - y0 + 1) as f32;
    let mut best_cov = 0.0f32;
    for x in xa..xb {
        let mut ink = 0usize;
        for y in y0..=y1 {
            // Allow +/- 1 px slant across the gap
            if img.get(x, y) != 0
                || img.get_clamped(x as i32 - 1, y as i32) != 0
                || img.get_clamped(x as i32 + 1, y as i32) != 0
            {
                ink += 1;
            }
        }
        let cov = ink as f32 / span;
        if cov > best_cov {
            best_cov = cov;
        }
    }
    best_cov
}

fn build_system(img: &BinaryImage, sys_idx: usize, mut sys_staves: Vec<DetectedStaff>) -> DetectedSystem {
    // Handle indented first systems cleanly by computing each system's own horizontal bounds.
    let x_left = sys_staves.iter().map(|s| s.x_left).min().unwrap_or(0);
    let x_right = sys_staves.iter().map(|s| s.x_right).max().unwrap_or(img.width.saturating_sub(1));
    let y_top = sys_staves.first().map(|s| s.y_top()).unwrap_or(0.0);
    let y_bottom = sys_staves.last().map(|s| s.y_bottom()).unwrap_or(0.0);

    let barlines = detect_system_barlines(img, &sys_staves, x_left, x_right);
    if let Some(first_bar) = barlines.first() {
        detect_system_braces(img, &mut sys_staves, first_bar.x);
    }
    let measures = barlines_to_measures(&barlines, x_left as i32, x_right as i32, &sys_staves);

    let staff_slots = (0..sys_staves.len()).collect();
    DetectedSystem {
        index: sys_idx,
        staves: sys_staves,
        staff_slots,
        x_left,
        x_right,
        y_top,
        y_bottom,
        barlines,
        measures,
    }
}

/// Detects curly piano braces `{` strictly left of the system's opening barline.
/// Distinguishes `{` (high vertical coverage + curves farther left in middle/bellies than at top/bottom tips)
/// from empty margin (coverage ~0) and straight orchestral brackets `[` (flat vertical left edge).
fn detect_system_braces(img: &BinaryImage, staves: &mut [DetectedStaff], bar0_x: i32) {
    if staves.len() < 2 || bar0_x < 10 {
        return;
    }
    for i in 0..staves.len() - 1 {
        let gap = staves[i + 1].y_top() - staves[i].y_bottom();
        let max_sp = staves[i].interline.max(staves[i + 1].interline).max(8.0);
        if gap < max_sp * 1.5 || gap > max_sp * 11.5 {
            continue;
        }
        let x_end = (bar0_x - 3).max(0) as usize;
        let x_start = x_end.saturating_sub((max_sp * 3.2).round() as usize);
        if x_end <= x_start + 5 {
            continue;
        }
        let y_top = staves[i].y_top().round().max(0.0) as usize;
        let y_bot = staves[i + 1].y_bottom().round().min((img.height - 1) as f32) as usize;
        if y_bot <= y_top + 20 {
            continue;
        }
        let total_h = y_bot - y_top + 1;
        let mut covered = 0usize;
        let mut left_xs: Vec<Option<f32>> = Vec::with_capacity(total_h);
        for y in y_top..=y_bot {
            let row = img.row(y);
            let mut found = None;
            for x in x_start..x_end {
                if row[x] != 0 {
                    found = Some(x as f32);
                    break;
                }
            }
            if found.is_some() {
                covered += 1;
            }
            left_xs.push(found);
        }
        let cov = covered as f32 / total_h as f32;
        if cov < 0.68 {
            continue;
        }
        // Check left-edge horizontal spread: a straight bracket `[` is flat (< 2 px spread),
        // whereas a curly piano brace `{` bows inward/outward by >= 3.5 px across its height.
        let mut xs_all: Vec<f32> = left_xs.iter().filter_map(|&v| v).collect();
        if xs_all.len() < 10 {
            continue;
        }
        xs_all.sort_by(|a, b| a.total_cmp(b));
        let p05 = xs_all[xs_all.len() / 20];
        let p95 = xs_all[(xs_all.len() * 19) / 20];
        let spread = p95 - p05;
        let band_med = |lo: f32, hi: f32| -> Option<f32> {
            let a = (total_h as f32 * lo) as usize;
            let b = ((total_h as f32 * hi) as usize).min(total_h);
            let mut vs: Vec<f32> = left_xs[a..b].iter().filter_map(|&v| v).collect();
            if vs.len() < 3 {
                return None;
            }
            vs.sort_by(|u, v| u.total_cmp(v));
            Some(vs[vs.len() / 2])
        };
        if let (Some(x_t), Some(x_ub), Some(x_lb), Some(x_b)) = (
            band_med(0.04, 0.14),
            band_med(0.22, 0.36),
            band_med(0.64, 0.78),
            band_med(0.86, 0.96),
        ) {
            let tip_avg = 0.5 * (x_t + x_b);
            let belly_avg = 0.5 * (x_ub + x_lb);
            if (tip_avg - belly_avg >= 1.8 && spread >= 3.5) || (cov >= 0.85 && spread >= 4.0) {
                staves[i].brace_to_next = true;
            }
        }
    }
}

/// Detect vertical barlines spanning all (or nearly all) staves in a system.
/// Handles slight page tilt (+/- 2 px horizontal tolerance) and grouped-family barlines
/// (where strings 1..3 and piano 4..5 have continuous vertical strokes inside each family
/// without necessarily crossing the white gap between Cello and Piano RH!).
fn detect_system_barlines(
    img: &BinaryImage,
    staves: &[DetectedStaff],
    x_left: usize,
    x_right: usize,
) -> Vec<Barline> {
    let n_staves = staves.len();
    if n_staves == 0 || x_right <= x_left + 10 {
        return Vec::new();
    }
    let avg_sp = staves.iter().map(|s| s.interline).sum::<f32>() / n_staves as f32;
    // Allow small margin left of x_left so slightly indented opening barline is never missed.
    let scan_start = x_left.saturating_sub((avg_sp * 1.5).round() as usize).max(2);
    let scan_end = (x_right + (avg_sp * 1.5).round() as usize).min(img.width.saturating_sub(3));
    if scan_end <= scan_start + 10 {
        return Vec::new();
    }
    let width = scan_end - scan_start;

    let mut is_bar_col = vec![false; width];
    let mut cov_arr = vec![0.0f32; width];

    for offset in 0..width {
        let x = scan_start + offset;
        let mut staves_full = 0usize;
        let mut staff_ink_frac_sum = 0.0f32;

        for st in staves {
            let y0 = st.line_y_at(0, x as f32).round().max(0.0) as usize;
            let y1 = st
                .line_y_at(4, x as f32)
                .round()
                .min((img.height - 1) as f32) as usize;
            let sh = (y1.saturating_sub(y0) + 1).max(1);
            let mut ink = 0usize;
            for y in y0..=y1 {
                if img.get(x, y) != 0
                    || img.get_clamped(x as i32 - 1, y as i32) != 0
                    || img.get_clamped(x as i32 + 1, y as i32) != 0
                    || img.get_clamped(x as i32 - 2, y as i32) != 0
                    || img.get_clamped(x as i32 + 2, y as i32) != 0
                {
                    ink += 1;
                }
            }
            let frac = ink as f32 / sh as f32;
            staff_ink_frac_sum += frac;
            if frac >= 0.88 {
                staves_full += 1;
            }
        }

        // Check if at least one adjacent intra-family gap (e.g. Vln->Vla or Piano RH->LH) is continuously filled.
        let mut any_gap_full = false;
        let mut total_gaps = 0usize;
        for s in 0..n_staves.saturating_sub(1) {
            let y0 = staves[s].line_y_at(4, x as f32).round() as usize + 2;
            let y1 = (staves[s + 1].line_y_at(0, x as f32).round() as usize).saturating_sub(2);
            if y1 > y0 + 4 {
                total_gaps += 1;
                let mut ink = 0usize;
                for y in y0..=y1 {
                    if y < img.height
                        && (img.get(x, y) != 0
                            || img.get_clamped(x as i32 - 1, y as i32) != 0
                            || img.get_clamped(x as i32 + 1, y as i32) != 0
                            || img.get_clamped(x as i32 - 2, y as i32) != 0
                            || img.get_clamped(x as i32 + 2, y as i32) != 0)
                    {
                        ink += 1;
                    }
                }
                if ink as f32 / (y1 - y0 + 1) as f32 >= 0.70 {
                    any_gap_full = true;
                }
            }
        }

        cov_arr[offset] = staff_ink_frac_sum / n_staves as f32;
        let enough_staves = if n_staves <= 2 {
            staves_full == n_staves
        } else {
            staves_full >= n_staves - 1
        };
        let gap_ok = n_staves == 1 || total_gaps == 0 || any_gap_full;

        // Single-staff systems (e.g. solo cello suites): reject tall stems attached to noteheads
        // by verifying neither immediate side carries dense vertical ink outside staff lines.
        let single_isolated = if n_staves == 1 {
            let st = &staves[0];
            let y0 = st.line_y_at(0, x as f32).round().max(0.0) as usize;
            let y1 = st
                .line_y_at(4, x as f32)
                .round()
                .min((img.height - 1) as f32) as usize;
            let side_pad = (st.interline * 0.45).round().max(3.0) as i32;
            let mut left_ink = 0usize;
            let mut right_ink = 0usize;
            let mut checked = 0usize;
            for y in y0..=y1 {
                let on_line = (0..5).any(|li| (y as f32 - st.line_y_at(li, x as f32)).abs() <= 2.0);
                if on_line {
                    continue;
                }
                checked += 1;
                if (3..=side_pad).any(|dx| img.get_clamped(x as i32 - dx, y as i32) != 0) {
                    left_ink += 1;
                }
                if (3..=side_pad).any(|dx| img.get_clamped(x as i32 + dx, y as i32) != 0) {
                    right_ink += 1;
                }
            }
            let max_side = left_ink.max(right_ink) as f32 / checked.max(1) as f32;
            max_side < 0.28
        } else {
            true
        };

        if enough_staves && gap_ok && single_isolated && cov_arr[offset] >= 0.86 {
            is_bar_col[offset] = true;
        }
    }

    // Group contiguous barline columns into candidate strokes.
    let mut strokes: Vec<(i32, i32, f32)> = Vec::new();
    let max_single_bar_w = (avg_sp * 0.90).round().max(10.0) as i32;
    let mut idx = 0usize;
    while idx < width {
        if !is_bar_col[idx] {
            idx += 1;
            continue;
        }
        let start = idx;
        let mut peak_cov = cov_arr[idx];
        while idx < width && is_bar_col[idx] {
            peak_cov = peak_cov.max(cov_arr[idx]);
            idx += 1;
        }
        let end = idx - 1;
        let stroke_w = (end - start + 1) as i32;
        if stroke_w <= max_single_bar_w {
            strokes.push(((scan_start + start) as i32, (scan_start + end) as i32, peak_cov));
        }
    }

    // Merge close strokes into double / final barlines (gap <= 1.6 * sp).
    let merge_gap = (avg_sp * 1.6).round().max(14.0) as i32;
    let mut merged: Vec<Barline> = Vec::new();
    for (sx0, sx1, cov) in strokes {
        if let Some(prev) = merged.last_mut() {
            if sx0 - prev.x_end <= merge_gap {
                let w1 = (prev.x_end - prev.x + 1) as f32;
                let w2 = (sx1 - sx0 + 1) as f32;
                prev.x_end = sx1;
                prev.staff_coverage = prev.staff_coverage.max(cov);
                prev.kind = if w2 > w1 * 1.45 && w2 >= 3.0 {
                    BarlineKind::Final
                } else {
                    BarlineKind::Double
                };
                continue;
            }
        }
        merged.push(Barline {
            x: sx0,
            x_end: sx1,
            kind: BarlineKind::Regular,
            staff_coverage: cov,
        });
    }

    merged
}

fn barlines_to_measures(
    barlines: &[Barline],
    x_left: i32,
    x_right: i32,
    staves: &[DetectedStaff],
) -> Vec<MeasureBox> {
    let avg_sp = staves.iter().map(|s| s.interline).sum::<f32>() / staves.len().max(1) as f32;
    let min_measure_w = (avg_sp * 5.0).round().max(40.0) as i32;

    let mut boundaries: Vec<(i32, BarlineKind)> = Vec::new();
    if let Some(first) = barlines.first() {
        // Skip the opening left-system barline if within 2.5*sp of x_left
        if first.x - x_left > (avg_sp * 2.5) as i32 {
            boundaries.push((x_left, BarlineKind::Regular));
        }
    } else {
        boundaries.push((x_left, BarlineKind::Regular));
    }

    for b in barlines {
        boundaries.push((b.x, b.kind));
    }

    // Ensure closing right boundary if last barline isn't near x_right
    if let Some(&(lx, _)) = boundaries.last() {
        if x_right - lx > (avg_sp * 4.5) as i32 {
            boundaries.push((x_right, BarlineKind::Regular));
        }
    }

    // Skip trailing key-change courtesy stub (e.g. p.18 sys.1 ends with a narrow key-change box after double barline!).
    let mut measures = Vec::new();
    for w in boundaries.windows(2) {
        let (x0, _) = w[0];
        let (x1, kind_after) = w[1];
        if x1 - x0 >= min_measure_w {
            measures.push(MeasureBox {
                index_in_system: measures.len(),
                x0,
                x1,
                barline_after: kind_after,
            });
        }
    }

    // Check if the very last measure is just a narrow courtesy key-change / empty box after a double barline.
    if measures.len() >= 2 {
        let last = measures.last().unwrap();
        let prev = &measures[measures.len() - 2];
        if prev.barline_after == BarlineKind::Double
            && (last.x1 - last.x0) < (avg_sp * 9.0) as i32
        {
            measures.pop();
        }
    }

    measures
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::staff::detect_staves;

    #[test]
    fn segments_five_staff_system_into_exact_measures() {
        let w = 1200;
        let h = 600;
        let mut img = BinaryImage::new(w, h);
        let top_ys = [60usize, 140, 220, 320, 420];
        let sps = [10usize, 10, 10, 14, 14];
        for (&ty, &sp) in top_ys.iter().zip(sps.iter()) {
            for l in 0..5 {
                let y = ty + l * sp;
                for x in 100..1100 {
                    img.set(x, y, 1);
                    img.set(x, y + 1, 1);
                }
            }
        }
        // Draw opening barline + 3 measure barlines + closing barline
        for bx in [100usize, 400, 650, 900, 1099] {
            for y in 60..=(420 + 4 * 14 + 1) {
                img.set(bx, y, 1);
                img.set(bx + 1, y, 1);
            }
        }
        let staves = detect_staves(&img);
        assert_eq!(staves.len(), 5);
        let systems = segment_systems(&img, staves);
        assert_eq!(systems.len(), 1);
        assert_eq!(systems[0].measures.len(), 4);
    }

    #[test]
    fn aligns_missing_top_staff_without_shifting_instruments() {
        let mk_staff = |idx: usize, top: f32, sp: f32| DetectedStaff {
            index: idx,
            line_ys: [vec![top], vec![top + sp], vec![top + 2.0 * sp], vec![top + 3.0 * sp], vec![top + 4.0 * sp]],
            strip_xs: vec![500.0],
            median_ys: [top, top + sp, top + 2.0 * sp, top + 3.0 * sp, top + 4.0 * sp],
            interline: sp,
            line_thickness: 1.5,
            x_left: 100,
            x_right: 1100,
            brace_to_next: idx == 3,
        };
        let full_staves = vec![
            mk_staff(0, 50.0, 13.0),
            mk_staff(1, 140.0, 13.0),
            mk_staff(2, 230.0, 13.0),
            mk_staff(3, 340.0, 18.0),
            mk_staff(4, 460.0, 18.0),
        ];
        // Second system is missing slot 0 (Violin)!
        let partial_staves = vec![
            mk_staff(0, 740.0, 13.0),
            mk_staff(1, 830.0, 13.0),
            mk_staff(2, 940.0, 18.0),
            mk_staff(3, 1060.0, 18.0),
        ];
        let mut systems = vec![
            DetectedSystem {
                index: 0,
                staff_slots: (0..5).collect(),
                y_top: 50.0,
                y_bottom: 532.0,
                staves: full_staves,
                x_left: 100,
                x_right: 1100,
                barlines: vec![],
                measures: vec![],
            },
            DetectedSystem {
                index: 1,
                staff_slots: (0..4).collect(),
                y_top: 740.0,
                y_bottom: 1132.0,
                staves: partial_staves,
                x_left: 100,
                x_right: 1100,
                barlines: vec![],
                measures: vec![],
            },
        ];
        align_system_staff_slots(&mut systems);
        assert_eq!(systems[0].staff_slots, vec![0, 1, 2, 3, 4]);
        assert_eq!(systems[1].staff_slots, vec![1, 2, 3, 4]);
    }
}
