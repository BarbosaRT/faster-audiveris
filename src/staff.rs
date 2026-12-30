use crate::image::BinaryImage;
use rayon::prelude::*;

/// A detected 5-line musical staff with piecewise-tracked line curves (handles residual skew/curvature)
/// and per-staff interline spacing (crucial for chamber scores where piano staves are larger than string staves).
#[derive(Debug, Clone)]
pub struct DetectedStaff {
    pub index: usize,
    /// Smoothed y-coordinate of each of the 5 lines (top = 0, bottom = 4) sampled at `strip_xs`.
    pub line_ys: [Vec<f32>; 5],
    pub strip_xs: Vec<f32>,
    /// Median y-coordinate of each line across the staff (top = 0, bottom = 4).
    pub median_ys: [f32; 5],
    /// Distance between adjacent staff lines in pixels (`sp`).
    pub interline: f32,
    /// Median thickness of a single staff line in pixels.
    pub line_thickness: f32,
    pub x_left: usize,
    pub x_right: usize,
    /// True if a curly piano brace `{` starts on this staff and connects to `index + 1`.
    pub brace_to_next: bool,
}

impl DetectedStaff {
    #[inline]
    pub fn y_top(&self) -> f32 {
        self.median_ys[0]
    }

    #[inline]
    pub fn y_bottom(&self) -> f32 {
        self.median_ys[4]
    }

    /// Interpolated y-coordinate of staff line `line_idx` (0=top, 4=bottom) at page x.
    pub fn line_y_at(&self, line_idx: usize, x: f32) -> f32 {
        let xs = &self.strip_xs;
        let ys = &self.line_ys[line_idx];
        if xs.is_empty() {
            return self.median_ys[line_idx];
        }
        if x <= xs[0] {
            return ys[0];
        }
        let last = xs.len() - 1;
        if x >= xs[last] {
            return ys[last];
        }
        // Linear search (only ~16 strips)
        for i in 0..last {
            if x >= xs[i] && x <= xs[i + 1] {
                let t = (x - xs[i]) / (xs[i + 1] - xs[i]).max(1.0);
                return ys[i] + t * (ys[i + 1] - ys[i]);
            }
        }
        self.median_ys[line_idx]
    }

    /// Bottom staff line (line 1 in musical numbering, index 4 here) at x.
    #[inline]
    pub fn bottom_line_y_at(&self, x: f32) -> f32 {
        self.line_y_at(4, x)
    }

    /// Converts a page y-coordinate at x into a half-step relative to the bottom staff line
    /// (0 = bottom line, 1 = bottom space, 8 = top line, negative = below, >8 = above).
    pub fn y_to_staff_step(&self, x: f32, y: f32) -> i32 {
        let y_bot = self.bottom_line_y_at(x);
        let y_top = self.line_y_at(0, x);
        let sp = ((y_bot - y_top) / 4.0).max(self.interline).max(1.0);
        ((y_bot - y) / (sp * 0.5)).round() as i32
    }

    /// Converts a staff step back to page y at x.
    pub fn staff_step_to_y(&self, x: f32, step: i32) -> f32 {
        let y_bot = self.bottom_line_y_at(x);
        let y_top = self.line_y_at(0, x);
        let sp = ((y_bot - y_top) / 4.0).max(self.interline).max(1.0);
        y_bot - (step as f32) * (sp * 0.5)
    }
}

#[derive(Debug, Clone)]
struct RawLine {
    y_center: f32,
    thickness: f32,
    coverage: f32,
}

/// Detect all 5-line staves on a binary page image using multi-strip local projections
/// (robust to residual skew, gentle page curvature, dense beams, and mixed string/piano staff scales).
pub fn detect_staves(img: &BinaryImage) -> Vec<DetectedStaff> {
    let w = img.width;
    let h = img.height;

    // Sample 5 narrower vertical strips across the page so residual skew, Dover spine curvature,
    // indented opening systems, and partial-width final systems all stay sharp inside each strip.
    let strip_w = ((w as f32 * 0.10) as usize).clamp(90, 320);
    let centers = [
        (w as f32 * 0.18) as usize,
        (w as f32 * 0.34) as usize,
        w / 2,
        (w as f32 * 0.66) as usize,
        (w as f32 * 0.82) as usize,
    ];
    let mut strip_candidates: Vec<Vec<RawLine>> = Vec::with_capacity(centers.len());
    for &cx in &centers {
        let xa = cx.saturating_sub(strip_w / 2).max(1);
        let xb = (xa + strip_w).min(w);
        strip_candidates.push(detect_strip_lines(img, xa, xb));
    }

    let min_sp = (h as f32 * 0.0022).max(5.5);
    let max_sp = (h as f32 * 0.016).max(38.0);
    let max_match_dy = (h as f32 * 0.0020).clamp(4.0, 8.0);

    // Build consensus raw lines from all 5 strips using running last-strip y so gentle keystone/spine
    // tilt chains smoothly from strip to strip (e.g. -14 px across page width on D.667 p.20!).
    // Each pool slot accepts at most ONE peak per strip (`*ls < s_idx`) and binds to the closest
    // match so dense 32nd-note beams inside a single strip cannot swallow an adjacent staff line.
    let mut pool: Vec<(f32, f32, f32, u8, u8)> = Vec::new(); // (y_sum, last_y, thick_max, strip_votes, last_strip)
    for (s_idx, list) in strip_candidates.iter().enumerate() {
        let su = s_idx as u8;
        for rl in list {
            let best_slot = pool
                .iter_mut()
                .enumerate()
                .filter_map(|(pi, slot)| {
                    if slot.4 >= su {
                        return None;
                    }
                    let d_strips = (s_idx as i32 - slot.4 as i32).max(1) as f32;
                    let step_tol = (max_match_dy * (0.75 + 0.35 * d_strips)).min(max_match_dy * 1.6);
                    let dist = (slot.1 - rl.y_center).abs();
                    if dist <= step_tol {
                        Some((pi, dist))
                    } else {
                        None
                    }
                })
                .min_by(|a, b| a.1.total_cmp(&b.1))
                .map(|(pi, _)| pi);

            if let Some(pi) = best_slot {
                let slot = &mut pool[pi];
                slot.0 += rl.y_center;
                slot.1 = rl.y_center;
                slot.2 = slot.2.max(rl.thickness);
                slot.3 = slot.3.saturating_add(1);
                slot.4 = su;
            } else {
                pool.push((rl.y_center, rl.y_center, rl.thickness, 1, su));
            }
        }
    }
    let mut merged: Vec<RawLine> = pool
        .into_iter()
        .filter(|&(_, _, _, votes, _)| votes >= 2)
        .map(|(ys, _, th, votes, _)| RawLine {
            y_center: ys / votes as f32,
            thickness: th,
            coverage: votes as f32 / centers.len() as f32,
        })
        .collect();
    merged.sort_by(|a, b| a.y_center.total_cmp(&b.y_center));

    // Also re-merge very close peaks (<= 4.5 px).
    let mut dedup: Vec<RawLine> = Vec::with_capacity(merged.len());
    for rl in merged {
        if let Some(prev) = dedup.last_mut() {
            if rl.y_center - prev.y_center <= 4.5 {
                let wsum = prev.coverage + rl.coverage;
                prev.y_center =
                    (prev.y_center * prev.coverage + rl.y_center * rl.coverage) / wsum.max(1e-5);
                prev.thickness = prev.thickness.max(rl.thickness);
                prev.coverage = prev.coverage.max(rl.coverage);
                continue;
            }
        }
        dedup.push(rl);
    }
    let merged = dedup;

    // Seed line centers from the center strip when available for exact center alignment.
    let _ = &strip_candidates;

    let mut staves: Vec<DetectedStaff> = Vec::new();
    let mut i = 0usize;
    while i + 3 < merged.len() {
        // Score valid 5-line windows; when a stray beam/slur line (low coverage) sits ~1*sp above
        // a real staff so BOTH `i..i+5` and `i+1..i+6` look spaced, pick the higher-coverage window!
        let check_window = |start: usize| -> Option<(f32, f32, [f32; 5])> {
            if start + 4 >= merged.len() {
                return None;
            }
            let ys = [
                merged[start].y_center,
                merged[start + 1].y_center,
                merged[start + 2].y_center,
                merged[start + 3].y_center,
                merged[start + 4].y_center,
            ];
            let ds = [ys[1] - ys[0], ys[2] - ys[1], ys[3] - ys[2], ys[4] - ys[3]];
            let dmin = ds.iter().copied().fold(f32::INFINITY, f32::min);
            let dmax = ds.iter().copied().fold(f32::NEG_INFINITY, f32::max);
            if dmin >= min_sp && dmax <= max_sp && dmax / dmin <= 1.28 {
                let cov_sum: f32 = (0..5).map(|k| merged[start + k].coverage).sum();
                let reg_bonus = (1.28 - (dmax / dmin)).max(0.0) * 1.5;
                Some((cov_sum + reg_bonus, dmax / dmin, ys))
            } else {
                None
            }
        };

        if let Some((score0, _, _)) = check_window(i) {
            // Advance past weak leading stray line(s) if shifting by +1 or +2 gives a stronger 5-line staff.
            let mut best_start = i;
            let mut best_score = score0;
            for shift in 1..=2 {
                if let Some((sc, _, _)) = check_window(i + shift) {
                    if sc > best_score + 0.05 {
                        best_score = sc;
                        best_start = i + shift;
                    }
                }
            }
            if best_start > i {
                i = best_start;
                continue;
            }
            let (_, _, ys) = check_window(i).unwrap();
            let ds = [ys[1] - ys[0], ys[2] - ys[1], ys[3] - ys[2], ys[4] - ys[3]];
            let sp = ds.iter().sum::<f32>() / 4.0;
            let thick = (0..5).map(|k| merged[i + k].thickness).sum::<f32>() / 5.0;
            let (x_left, x_right) = find_staff_x_bounds(img, &ys, sp);
            if x_right > x_left + (w / 4) {
                let (strip_xs, line_ys, refined_thick) =
                    track_staff_curves(img, &ys, sp, x_left, x_right, thick);
                let mut med_ys = [0.0f32; 5];
                for l in 0..5 {
                    let mut tmp = line_ys[l].clone();
                    tmp.sort_by(|a, b| a.total_cmp(b));
                    med_ys[l] = tmp[tmp.len() / 2];
                }
                let refined_sp = (med_ys[4] - med_ys[0]) / 4.0;
                staves.push(DetectedStaff {
                    index: staves.len(),
                    line_ys,
                    strip_xs,
                    median_ys: med_ys,
                    interline: refined_sp,
                    line_thickness: refined_thick,
                    x_left,
                    x_right,
                    brace_to_next: false,
                });
            }
            i += 5;
            continue;
        }
        // Fallback: if 4 consecutive lines match spacing and 1 line is missing (broken/merged hairline),
        // interpolate top, bottom, OR an interior missing line (`2*sp` gap)!
        if i + 3 < merged.len() {
            let d0 = merged[i + 1].y_center - merged[i].y_center;
            let d1 = merged[i + 2].y_center - merged[i + 1].y_center;
            let d2 = merged[i + 3].y_center - merged[i + 2].y_center;
            let ds3 = [d0, d1, d2];
            let mn = ds3.iter().copied().fold(f32::INFINITY, f32::min);
            let mx = ds3.iter().copied().fold(f32::NEG_INFINITY, f32::max);

            let mut recovered_ys: Option<[f32; 5]> = None;
            if mn >= min_sp && mx <= max_sp && mx / mn <= 1.24 {
                let sp = (d0 + d1 + d2) / 3.0;
                let cand_top = merged[i].y_center - sp;
                let cand_bot = merged[i + 3].y_center + sp;
                let score_top = strip_row_coverage_at(img, cand_top, w / 2, strip_w);
                let score_bot = strip_row_coverage_at(img, cand_bot, w / 2, strip_w);
                if score_top.max(score_bot) > 0.30 {
                    recovered_ys = Some(if score_top >= score_bot {
                        [
                            cand_top,
                            merged[i].y_center,
                            merged[i + 1].y_center,
                            merged[i + 2].y_center,
                            merged[i + 3].y_center,
                        ]
                    } else {
                        [
                            merged[i].y_center,
                            merged[i + 1].y_center,
                            merged[i + 2].y_center,
                            merged[i + 3].y_center,
                            cand_bot,
                        ]
                    });
                }
            } else {
                // Interior missing line: exactly one gap is ~2*sp and the other two are ~sp.
                let mut sorted_d = ds3;
                sorted_d.sort_by(|a, b| a.total_cmp(b));
                let sp_est = 0.5 * (sorted_d[0] + sorted_d[1]);
                if sp_est >= min_sp
                    && sp_est <= max_sp
                    && sorted_d[1] / sorted_d[0] <= 1.22
                    && (sorted_d[2] / sp_est - 2.0).abs() <= 0.28
                {
                    let (ys, miss_y) = if (d0 - sorted_d[2]).abs() < 1e-3 {
                        let my = 0.5 * (merged[i].y_center + merged[i + 1].y_center);
                        (
                            [
                                merged[i].y_center,
                                my,
                                merged[i + 1].y_center,
                                merged[i + 2].y_center,
                                merged[i + 3].y_center,
                            ],
                            my,
                        )
                    } else if (d1 - sorted_d[2]).abs() < 1e-3 {
                        let my = 0.5 * (merged[i + 1].y_center + merged[i + 2].y_center);
                        (
                            [
                                merged[i].y_center,
                                merged[i + 1].y_center,
                                my,
                                merged[i + 2].y_center,
                                merged[i + 3].y_center,
                            ],
                            my,
                        )
                    } else {
                        let my = 0.5 * (merged[i + 2].y_center + merged[i + 3].y_center);
                        (
                            [
                                merged[i].y_center,
                                merged[i + 1].y_center,
                                merged[i + 2].y_center,
                                my,
                                merged[i + 3].y_center,
                            ],
                            my,
                        )
                    };
                    if strip_row_coverage_at(img, miss_y, w / 2, strip_w) > 0.25 {
                        recovered_ys = Some(ys);
                    }
                }
            }

            if let Some(ys) = recovered_ys {
                let sp = (ys[4] - ys[0]) / 4.0;
                let (x_left, x_right) = find_staff_x_bounds(img, &ys, sp);
                if x_right > x_left + (w / 4) {
                    let thick = (0..4).map(|k| merged[i + k].thickness).sum::<f32>() / 4.0;
                    let (strip_xs, line_ys, refined_thick) =
                        track_staff_curves(img, &ys, sp, x_left, x_right, thick);
                    let mut med_ys = [0.0f32; 5];
                    for l in 0..5 {
                        let mut tmp = line_ys[l].clone();
                        tmp.sort_by(|a, b| a.total_cmp(b));
                        med_ys[l] = tmp[tmp.len() / 2];
                    }
                    let refined_sp = (med_ys[4] - med_ys[0]) / 4.0;
                    staves.push(DetectedStaff {
                        index: staves.len(),
                        line_ys,
                        strip_xs,
                        median_ys: med_ys,
                        interline: refined_sp,
                        line_thickness: refined_thick,
                        x_left,
                        x_right,
                        brace_to_next: false,
                    });
                    i += 4;
                    continue;
                }
            }
        }
        i += 1;
    }

    // Detect curly piano braces connecting consecutive staves.
    detect_piano_braces(img, &mut staves);
    staves
}

fn detect_strip_lines(img: &BinaryImage, xa: usize, xb: usize) -> Vec<RawLine> {
    let sw = xb.saturating_sub(xa);
    if sw == 0 {
        return Vec::new();
    }
    let min_cov = (sw as f32 * 0.70) as usize;
    let max_thick = ((img.height as f32 * 0.0022).round() as usize).clamp(4, 9);
    let mut out = Vec::new();
    let mut in_run = false;
    let mut start = 0usize;
    let mut peak = 0usize;
    for y in 0..img.height {
        let row = &img.row(y)[xa..xb];
        let cnt = row.iter().map(|&v| v as usize).sum::<usize>();
        if cnt >= min_cov {
            if !in_run {
                in_run = true;
                start = y;
                peak = cnt;
            } else if cnt > peak {
                peak = cnt;
            }
        } else if in_run {
            let end = y - 1;
            let thick = end - start + 1;
            if thick <= max_thick {
                out.push(RawLine {
                    y_center: 0.5 * (start + end) as f32,
                    thickness: thick as f32,
                    coverage: peak as f32 / sw as f32,
                });
            }
            in_run = false;
        }
    }
    out
}

fn strip_row_coverage_at(img: &BinaryImage, y_f: f32, cx: usize, sw: usize) -> f32 {
    let xa = cx.saturating_sub(sw / 2);
    let xb = (xa + sw).min(img.width);
    let yc = y_f.round() as i32;
    let mut best = 0usize;
    for dy in -4..=4 {
        let y = yc + dy;
        if y >= 0 && (y as usize) < img.height {
            let row = &img.row(y as usize)[xa..xb];
            let cnt = row.iter().map(|&v| v as usize).sum::<usize>();
            best = best.max(cnt);
        }
    }
    best as f32 / (xb - xa).max(1) as f32
}

fn find_staff_x_bounds(img: &BinaryImage, ys: &[f32; 5], sp: f32) -> (usize, usize) {
    let w = img.width;
    let tol = (sp * 0.25).round().max(2.0) as i32;
    let mut active = vec![false; w];
    for (x, slot) in active.iter_mut().enumerate() {
        let mut hit = 0u8;
        for &yf in ys {
            let yc = yf.round() as i32;
            let mut found = false;
            for dy in -tol..=tol {
                if img.get_clamped(x as i32, yc + dy) != 0 {
                    found = true;
                    break;
                }
            }
            if found {
                hit += 1;
            }
        }
        if hit >= 4 {
            *slot = true;
        }
    }
    // Require sustained run of at least 12 active columns to ignore margin specks
    let win = 12usize;
    let mut x_left = 0usize;
    for x in 0..w.saturating_sub(win) {
        if active[x..x + win].iter().filter(|&&b| b).count() >= 10 {
            x_left = x;
            break;
        }
    }
    let mut x_right = w.saturating_sub(1);
    for x in (win..w).rev() {
        if active[x - win..x].iter().filter(|&&b| b).count() >= 10 {
            x_right = x;
            break;
        }
    }
    (x_left, x_right)
}

fn track_staff_curves(
    img: &BinaryImage,
    init_ys: &[f32; 5],
    sp: f32,
    x_left: usize,
    x_right: usize,
    fallback_thick: f32,
) -> (Vec<f32>, [Vec<f32>; 5], f32) {
    let num_strips = 16usize;
    let span = (x_right - x_left).max(1);
    let strip_w = (span as f32 / num_strips as f32).max(1.0);
    let search_half = (sp * 0.35).round().max(3.0) as i32;

    let mut strip_xs = Vec::with_capacity(num_strips);
    let mut bounds: Vec<(usize, usize)> = Vec::with_capacity(num_strips);
    for s in 0..num_strips {
        let sx0 = x_left + (s as f32 * strip_w) as usize;
        let sx1 = (x_left + ((s + 1) as f32 * strip_w) as usize).min(x_right + 1);
        if sx1 > sx0 {
            strip_xs.push((sx0 + sx1) as f32 * 0.5);
            bounds.push((sx0, sx1));
        }
    }
    let actual_strips = bounds.len();
    let mut line_ys: [Vec<f32>; 5] = [
        vec![0.0; actual_strips],
        vec![0.0; actual_strips],
        vec![0.0; actual_strips],
        vec![0.0; actual_strips],
        vec![0.0; actual_strips],
    ];
    let mut thick_samples: Vec<usize> = Vec::new();
    if actual_strips == 0 {
        return (strip_xs, line_ys, fallback_thick.clamp(1.0, 5.0));
    }

    let track_one = |s: usize, prev_ys: &[f32; 5], thick_samples: &mut Vec<usize>| -> [f32; 5] {
        let (sx0, sx1) = bounds[s];
        let mut out = *prev_ys;
        let mut deltas: Vec<f32> = Vec::with_capacity(5);
        for l in 0..5 {
            let expected = prev_ys[l];
            let yc = expected.round() as i32;
            let mut best_y = expected;
            let mut best_cnt = 0usize;
            for dy in -search_half..=search_half {
                let yy = yc + dy;
                if yy < 0 || yy as usize >= img.height {
                    continue;
                }
                let row = &img.row(yy as usize)[sx0..sx1];
                let cnt = row.iter().map(|&v| v as usize).sum::<usize>();
                if cnt > best_cnt {
                    best_cnt = cnt;
                    best_y = yy as f32;
                }
            }
            if best_cnt >= (sx1 - sx0) / 3 {
                let by = best_y.round() as i32;
                let mut wy = 0.0f32;
                let mut ws = 0.0f32;
                let mut t_cnt = 0usize;
                let thr = best_cnt / 2;
                for dy in -3..=3 {
                    let yy = by + dy;
                    if yy < 0 || yy as usize >= img.height {
                        continue;
                    }
                    let row = &img.row(yy as usize)[sx0..sx1];
                    let cnt = row.iter().map(|&v| v as usize).sum::<usize>();
                    if cnt >= thr {
                        wy += yy as f32 * cnt as f32;
                        ws += cnt as f32;
                        t_cnt += 1;
                    }
                }
                if ws > 0.0 {
                    best_y = wy / ws;
                }
                if t_cnt > 0 && t_cnt <= 8 {
                    thick_samples.push(t_cnt);
                }
                out[l] = best_y;
                deltas.push(best_y - expected);
            }
        }
        // Keep the 5 lines rigidly parallel if a heavy beam/slur pulls a single line > 0.25*sp off the median shift.
        if deltas.len() >= 3 {
            deltas.sort_by(|a, b| a.total_cmp(b));
            let med_d = deltas[deltas.len() / 2];
            for l in 0..5 {
                if (out[l] - (prev_ys[l] + med_d)).abs() > sp * 0.24 {
                    out[l] = prev_ys[l] + med_d;
                }
            }
        }
        out
    };

    // Track from the CENTER strip outward (both left and right) so `init_ys` always starts locked cleanly!
    let mid = actual_strips / 2;
    let center_ys = track_one(mid, init_ys, &mut thick_samples);
    for l in 0..5 {
        line_ys[l][mid] = center_ys[l];
    }
    let mut prev = center_ys;
    for s in (mid + 1)..actual_strips {
        prev = track_one(s, &prev, &mut thick_samples);
        for l in 0..5 {
            line_ys[l][s] = prev[l];
        }
    }
    let mut prev = center_ys;
    for s in (0..mid).rev() {
        prev = track_one(s, &prev, &mut thick_samples);
        for l in 0..5 {
            line_ys[l][s] = prev[l];
        }
    }

    let refined_thick = if !thick_samples.is_empty() {
        thick_samples.sort_unstable();
        thick_samples[thick_samples.len() / 2] as f32
    } else {
        fallback_thick.clamp(1.0, 5.0)
    };
    (strip_xs, line_ys, refined_thick)
}

/// Detect curly piano braces `{` in the left margin spanning two adjacent staves.
fn detect_piano_braces(img: &BinaryImage, staves: &mut [DetectedStaff]) {
    let n = staves.len();
    for i in 0..n.saturating_sub(1) {
        let gap = staves[i + 1].y_top() - staves[i].y_bottom();
        let max_sp = staves[i].interline.max(staves[i + 1].interline);
        if gap < max_sp * 1.5 || gap > max_sp * 9.0 {
            continue;
        }
        let x_right = staves[i].x_left.min(staves[i + 1].x_left);
        if x_right < 6 {
            continue;
        }
        let search_w = (max_sp * 2.8).round() as usize;
        let x_left = x_right.saturating_sub(search_w).max(0);
        // Stop just left of the connecting left barline (2 px margin)
        let x_end = x_right.saturating_sub(2);
        if x_end <= x_left + 4 {
            continue;
        }

        let y_top = staves[i].y_top().round().max(0.0) as usize;
        let y_bot = staves[i + 1].y_bottom().round().min((img.height - 1) as f32) as usize;
        if y_bot <= y_top + 20 {
            continue;
        }
        let total_h = (y_bot - y_top + 1) as usize;

        // For each row in [y_top..=y_bot], find the leftmost ink pixel in [x_left..x_end].
        let mut covered_rows = 0usize;
        let mut left_profile = Vec::with_capacity(total_h);
        for y in y_top..=y_bot {
            let row = img.row(y);
            let mut found = None;
            for x in x_left..x_end {
                if row[x] != 0 {
                    found = Some(x);
                    break;
                }
            }
            if let Some(lx) = found {
                covered_rows += 1;
                left_profile.push(Some(lx as f32));
            } else {
                left_profile.push(None);
            }
        }
        let cov_ratio = covered_rows as f32 / total_h as f32;
        if cov_ratio < 0.72 {
            continue;
        }

        // Measure the median leftmost x in three bands: upper (10..30%), middle (44..56%), lower (70..90%).
        let band_min_x = |lo_pct: f32, hi_pct: f32| -> Option<f32> {
            let a = (total_h as f32 * lo_pct) as usize;
            let b = ((total_h as f32 * hi_pct) as usize).min(total_h);
            let mut xs: Vec<f32> = left_profile[a..b].iter().filter_map(|&v| v).collect();
            if xs.len() < 3 {
                return None;
            }
            xs.sort_by(|u, v| u.total_cmp(v));
            Some(xs[xs.len() / 2])
        };

        if let (Some(xu), Some(xm), Some(xl)) = (
            band_min_x(0.08, 0.25),
            band_min_x(0.44, 0.56),
            band_min_x(0.75, 0.92),
        ) {
            // Curly brace `{` protrudes distinctly to the LEFT at the vertical midpoint!
            let protrusion = (xu.min(xl)) - xm;
            if protrusion >= (max_sp * 0.25).max(3.0) {
                staves[i].brace_to_next = true;
            }
        }
    }
}

/// Remove horizontal staff lines from `img`, preserving any pixel that belongs to a vertical run
/// longer than `max_erase_run` (stems, noteheads, barlines, accidentals, clefs, steep slurs).
pub fn remove_staff_lines(img: &BinaryImage, staves: &[DetectedStaff]) -> BinaryImage {
    let w = img.width;
    let h = img.height;
    let mut out = img.clone();

    // Mark pixels to erase per staff in parallel into a mask (non-overlapping vertically per staff).
    let erase_coords: Vec<(usize, usize)> = staves
        .par_iter()
        .flat_map(|staff| {
            let mut pts = Vec::new();
            let sp = staff.interline;
            let max_erase_run = ((staff.line_thickness + 1.5).round() as usize)
                .max(((sp * 0.28).round() as usize).max(2))
                .min((sp * 0.46).round().max(2.0) as usize);
            let search_pad = (staff.line_thickness.ceil() as i32 + 1).max(2);

            for line_idx in 0..5 {
                for x in staff.x_left..=staff.x_right.min(w - 1) {
                    let y_est = staff.line_y_at(line_idx, x as f32).round() as i32;
                    // Find contiguous ink pixels intersecting [y_est - search_pad .. y_est + search_pad]
                    let mut y_lo = y_est - search_pad;
                    let mut y_hi = y_est + search_pad;
                    // Locate first ink in search window
                    let mut found_y = None;
                    for yy in y_lo..=y_hi {
                        if img.get_clamped(x as i32, yy) != 0 {
                            found_y = Some(yy);
                            break;
                        }
                    }
                    let Some(mut yy) = found_y else { continue };
                    // Expand run upward & downward
                    y_lo = yy;
                    while y_lo > 0 && img.get_clamped(x as i32, y_lo - 1) != 0 {
                        y_lo -= 1;
                    }
                    y_hi = yy;
                    while (y_hi + 1) < h as i32 && img.get_clamped(x as i32, y_hi + 1) != 0 {
                        y_hi += 1;
                    }
                    let run_len = (y_hi - y_lo + 1) as usize;
                    if run_len <= max_erase_run {
                        while yy <= y_hi {
                            if yy >= 0 && (yy as usize) < h {
                                pts.push((x, yy as usize));
                            }
                            yy += 1;
                        }
                    }
                }
            }
            pts
        })
        .collect();

    for (x, y) in erase_coords {
        out.set(x, y, 0);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_mixed_scale_staves_and_removes_lines_keeping_stems() {
        let w = 1000;
        let h = 600;
        let mut img = BinaryImage::new(w, h);
        // String staff: interline = 12 px
        for l in 0..5 {
            let y = 100 + l * 12;
            for x in 100..900 {
                img.set(x, y, 1);
                img.set(x, y + 1, 1);
            }
        }
        // Piano staff: interline = 18 px (1.5x larger!)
        for l in 0..5 {
            let y = 280 + l * 18;
            for x in 100..900 {
                img.set(x, y, 1);
                img.set(x, y + 1, 1);
            }
        }
        // Vertical stem crossing string staff at x=300
        for y in 95..160 {
            img.set(300, y, 1);
            img.set(301, y, 1);
        }

        let staves = detect_staves(&img);
        assert_eq!(staves.len(), 2, "expected 2 staves, got {}", staves.len());
        assert!((staves[0].interline - 12.0).abs() < 1.0);
        assert!((staves[1].interline - 18.0).abs() < 1.0);

        let nostaff = remove_staff_lines(&img, &staves);
        assert_eq!(nostaff.get(500, 100), 0, "staff line should be erased");
        assert_eq!(nostaff.get(300, 100), 1, "stem crossing staff line must be preserved");
        assert_eq!(nostaff.get(300, 130), 1);
    }

    #[test]
    fn recovers_missing_interior_staff_line() {
        let w = 1000;
        let h = 400;
        let mut img = BinaryImage::new(w, h);
        // 5-line staff with sp=14, middle line (l=2, y=128) broken/faint except in center!
        for l in 0..5 {
            let y = 100 + l * 14;
            if l == 2 {
                for x in 460..540 {
                    img.set(x, y, 1);
                    img.set(x, y + 1, 1);
                }
            } else {
                for x in 100..900 {
                    img.set(x, y, 1);
                    img.set(x, y + 1, 1);
                }
            }
        }
        let staves = detect_staves(&img);
        assert_eq!(staves.len(), 1, "should recover staff with missing interior line");
        assert!((staves[0].interline - 14.0).abs() < 1.2);
    }
}
