use anyhow::{bail, Context, Result};
use rayon::prelude::*;
use std::fs::File;
use std::io::{BufRead, BufReader, Read};
use std::path::Path;

/// Row-major grayscale image (0 = black, 255 = white).
#[derive(Debug, Clone)]
pub struct GrayImage {
    pub width: usize,
    pub height: usize,
    pub data: Vec<u8>,
}

/// Row-major binary image (1 = ink/black, 0 = paper/white).
#[derive(Debug, Clone)]
pub struct BinaryImage {
    pub width: usize,
    pub height: usize,
    pub data: Vec<u8>,
}

impl BinaryImage {
    pub fn new(width: usize, height: usize) -> Self {
        Self {
            width,
            height,
            data: vec![0u8; width * height],
        }
    }

    #[inline(always)]
    pub fn get(&self, x: usize, y: usize) -> u8 {
        self.data[y * self.width + x]
    }

    #[inline(always)]
    pub fn get_clamped(&self, x: i32, y: i32) -> u8 {
        if x < 0 || y < 0 || x >= self.width as i32 || y >= self.height as i32 {
            0
        } else {
            self.data[y as usize * self.width + x as usize]
        }
    }

    #[inline(always)]
    pub fn set(&mut self, x: usize, y: usize, val: u8) {
        self.data[y * self.width + x] = val;
    }

    #[inline(always)]
    pub fn row(&self, y: usize) -> &[u8] {
        let start = y * self.width;
        &self.data[start..start + self.width]
    }

    #[inline(always)]
    pub fn row_mut(&mut self, y: usize) -> &mut [u8] {
        let start = y * self.width;
        &mut self.data[start..start + self.width]
    }

    /// Count ink pixels inside inclusive-exclusive rectangle `[x0..x1, y0..y1]`.
    pub fn count_ink(&self, x0: usize, y0: usize, x1: usize, y1: usize) -> usize {
        let x0 = x0.min(self.width);
        let x1 = x1.min(self.width);
        let y0 = y0.min(self.height);
        let y1 = y1.min(self.height);
        let mut total = 0usize;
        for y in y0..y1 {
            let r = &self.data[y * self.width + x0..y * self.width + x1];
            let mut row_sum = 0u32;
            for &v in r {
                row_sum += v as u32;
            }
            total += row_sum as usize;
        }
        total
    }

    /// Horizontal projection (ink count per row).
    pub fn horizontal_projection(&self) -> Vec<u32> {
        self.data
            .par_chunks(self.width)
            .map(|row| {
                let mut s = 0u32;
                for &v in row {
                    s += v as u32;
                }
                s
            })
            .collect()
    }

    /// Estimate page skew angle (degrees) using coarse-to-fine projection variance maximization
    /// over vertical top-edge ink transitions (`row[x] == 1 && prev_row[x] == 0`) with `step_y = 1`
    /// to eliminate vertical-subsampling Moiré aliasing at 0.0 deg.
    pub fn estimate_skew_deg(&self) -> f64 {
        let step_x = (self.width / 320).max(1);
        let mut pts: Vec<(f32, f32)> = Vec::with_capacity(48_000);
        let cx = self.width as f32 * 0.5;
        let cy = self.height as f32 * 0.5;
        // Sample full-density vertical edges (step_y = 1) so horizontal staff lines never alias with 0 deg!
        for y in 1..self.height {
            let prev = self.row(y - 1);
            let row = self.row(y);
            let mut x = 0;
            while x < self.width {
                if row[x] != 0 && prev[x] == 0 {
                    pts.push((x as f32 - cx, y as f32 - cy));
                }
                x += step_x;
            }
        }
        if pts.len() < 100 {
            return 0.0;
        }
        // Cap point count evenly if page is extremely dense (keeps skew estimation < ~8 ms).
        if pts.len() > 60_000 {
            let stride = (pts.len() / 50_000).max(2);
            pts = pts.into_iter().step_by(stride).collect();
        }

        // 1-px vertical bins preserve razor-sharp peaks even for +/-0.05 deg tilt.
        let max_bins = self.height + 160;
        let offset = max_bins as f32 * 0.5;

        let score_angle = |deg: f64| -> f64 {
            let rad = deg.to_radians() as f32;
            let s = rad.sin();
            let c = rad.cos();
            let mut bins = vec![0u32; max_bins];
            for &(px, py) in &pts {
                let ry = -px * s + py * c + offset;
                let idx = ry as i32;
                if idx >= 0 && (idx as usize) < max_bins {
                    bins[idx as usize] += 1;
                }
            }
            let mut var = 0.0f64;
            for b in bins {
                let bf = b as f64;
                var += bf * bf;
            }
            var
        };

        // Coarse pass: -2.0 to +2.0 deg in 0.2 deg steps
        let mut best_deg = 0.0;
        let mut best_score = score_angle(0.0);
        let mut d = -2.0f64;
        while d <= 2.001 {
            let sc = score_angle(d);
            if sc > best_score {
                best_score = sc;
                best_deg = d;
            }
            d += 0.2;
        }
        // Fine pass: +/-0.25 deg in 0.025 deg steps
        let mut f = best_deg - 0.25;
        let end = best_deg + 0.25;
        while f <= end + 0.001 {
            let sc = score_angle(f);
            if sc > best_score {
                best_score = sc;
                best_deg = f;
            }
            f += 0.025;
        }
        best_deg
    }

    /// Rotate the binary image by `-angle_deg` to level horizontal staff lines.
    pub fn deskew(&self, angle_deg: f64) -> Self {
        if angle_deg.abs() < 0.04 {
            return self.clone();
        }
        let w = self.width;
        let h = self.height;
        let cx = w as f64 * 0.5;
        let cy = h as f64 * 0.5;
        let rad = angle_deg.to_radians();
        let cos_a = rad.cos();
        let sin_a = rad.sin();
        let src = &self.data;

        let mut out = vec![0u8; w * h];
        out.par_chunks_mut(w).enumerate().for_each(|(y, dst_row)| {
            let dy = y as f64 - cy;
            let base_sx = cx - dy * sin_a;
            let base_sy = cy + dy * cos_a;
            for (x, dst) in dst_row.iter_mut().enumerate() {
                let dx = x as f64 - cx;
                let sx = (base_sx + dx * cos_a + 0.5) as i32;
                let sy = (base_sy + dx * sin_a + 0.5) as i32;
                if sx >= 0 && sy >= 0 && sx < w as i32 && sy < h as i32 {
                    *dst = src[sy as usize * w + sx as usize];
                }
            }
        });
        Self {
            width: w,
            height: h,
            data: out,
        }
    }
}

fn read_netpbm_header<R: BufRead>(reader: &mut R) -> Result<(String, usize, usize, Option<u32>)> {
    let mut magic = String::new();
    let mut tokens: Vec<String> = Vec::new();
    let need_tokens = |m: &str| if m == "P4" { 3 } else { 4 };

    while tokens.is_empty() || tokens.len() < need_tokens(&magic) {
        let mut line = String::new();
        let n = reader.read_line(&mut line)?;
        if n == 0 {
            bail!("Unexpected EOF in Netpbm header");
        }
        let mut s = line.as_str();
        if let Some(pos) = s.find('#') {
            s = &s[..pos];
        }
        for tok in s.split_whitespace() {
            if tokens.is_empty() {
                magic = tok.to_string();
            }
            tokens.push(tok.to_string());
        }
        if !tokens.is_empty() && tokens.len() >= need_tokens(&magic) {
            break;
        }
    }

    let w: usize = tokens[1].parse().context("Invalid Netpbm width")?;
    let h: usize = tokens[2].parse().context("Invalid Netpbm height")?;
    let maxval = if magic == "P4" {
        None
    } else {
        Some(tokens[3].parse::<u32>().context("Invalid Netpbm maxval")?)
    };
    Ok((magic, w, h, maxval))
}

/// Loads a raw P4 PBM file directly into a `BinaryImage`.
/// If `downsample_2x` is true (e.g., 600 DPI -> 300 DPI), downsamples on-the-fly during decode!
pub fn load_pbm_binary(path: &Path, downsample_2x: bool) -> Result<BinaryImage> {
    let file = File::open(path).with_context(|| format!("Open PBM {}", path.display()))?;
    let mut reader = BufReader::with_capacity(256 * 1024, file);
    let (magic, w, h, _) = read_netpbm_header(&mut reader)?;
    if magic != "P4" {
        bail!("Expected P4 PBM, got {} in {}", magic, path.display());
    }
    let row_bytes = (w + 7) / 8;
    let mut raw = vec![0u8; row_bytes * h];
    reader.read_exact(&mut raw)?;

    if !downsample_2x {
        let mut out = vec![0u8; w * h];
        out.par_chunks_mut(w).enumerate().for_each(|(y, dst)| {
            let src = &raw[y * row_bytes..(y + 1) * row_bytes];
            for (x, d) in dst.iter_mut().enumerate() {
                *d = (src[x >> 3] >> (7 - (x & 7))) & 1;
            }
        });
        return Ok(BinaryImage {
            width: w,
            height: h,
            data: out,
        });
    }

    // 2x2 downsample: pixel is ink if >= 2 of 4 source bits are ink, OR if a full 2-pixel
    // horizontal/vertical stroke is present (count >= 2 covers both).
    let dw = w / 2;
    let dh = h / 2;
    let mut out = vec![0u8; dw * dh];
    // Precompute popcount for pairs of bits at positions (6,7), (4,5), (2,3), (0,1).
    out.par_chunks_mut(dw).enumerate().for_each(|(dy, dst)| {
        let r0 = &raw[(dy * 2) * row_bytes..(dy * 2 + 1) * row_bytes];
        let r1 = &raw[(dy * 2 + 1) * row_bytes..(dy * 2 + 2) * row_bytes];
        for dx in 0..dw {
            let byte_idx = dx >> 2;
            let shift = (3 - (dx & 3)) * 2;
            let b0 = (r0[byte_idx] >> shift) & 0b11;
            let b1 = (r1[byte_idx] >> shift) & 0b11;
            let cnt = b0.count_ones() + b1.count_ones();
            dst[dx] = if cnt >= 2 { 1 } else { 0 };
        }
    });
    Ok(BinaryImage {
        width: dw,
        height: dh,
        data: out,
    })
}

/// Loads a P5 PGM grayscale image.
pub fn load_pgm_gray(path: &Path) -> Result<GrayImage> {
    let file = File::open(path).with_context(|| format!("Open PGM {}", path.display()))?;
    let mut reader = BufReader::with_capacity(256 * 1024, file);
    let (magic, w, h, maxval) = read_netpbm_header(&mut reader)?;
    if magic != "P5" {
        bail!("Expected P5 PGM, got {} in {}", magic, path.display());
    }
    if maxval.unwrap_or(255) != 255 {
        bail!("Unsupported PGM maxval {:?}", maxval);
    }
    let mut data = vec![0u8; w * h];
    reader.read_exact(&mut data)?;
    Ok(GrayImage {
        width: w,
        height: h,
        data,
    })
}

/// Loads an arbitrary image file (PNG, PGM, PBM) as `BinaryImage`.
pub fn load_image_binary(path: &Path, force_downsample_600: bool) -> Result<BinaryImage> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "pbm" => {
            // Probe width quickly to decide 2x downsample for 600 DPI scans
            let file = File::open(path)?;
            let mut reader = BufReader::new(file);
            let (_, w, _, _) = read_netpbm_header(&mut reader)?;
            let ds = force_downsample_600 && w >= 4200;
            load_pbm_binary(path, ds)
        }
        "pgm" => {
            let gray = load_pgm_gray(path)?;
            Ok(sauvola_binarize(&gray, 31, 0.18))
        }
        _ => {
            let img = image::open(path)
                .with_context(|| format!("Decode image {}", path.display()))?
                .to_luma8();
            let gray = GrayImage {
                width: img.width() as usize,
                height: img.height() as usize,
                data: img.into_raw(),
            };
            let bin = sauvola_binarize(&gray, 31, 0.18);
            if force_downsample_600 && bin.width >= 4200 {
                Ok(downsample_binary_2x(&bin))
            } else {
                Ok(bin)
            }
        }
    }
}

pub fn downsample_binary_2x(img: &BinaryImage) -> BinaryImage {
    let dw = img.width / 2;
    let dh = img.height / 2;
    let w = img.width;
    let src = &img.data;
    let mut out = vec![0u8; dw * dh];
    out.par_chunks_mut(dw).enumerate().for_each(|(dy, dst)| {
        let r0 = &src[(dy * 2) * w..(dy * 2 + 1) * w];
        let r1 = &src[(dy * 2 + 1) * w..(dy * 2 + 2) * w];
        for (dx, d) in dst.iter_mut().enumerate() {
            let x = dx * 2;
            let cnt = r0[x] + r0[x + 1] + r1[x] + r1[x + 1];
            *d = if cnt >= 2 { 1 } else { 0 };
        }
    });
    BinaryImage {
        width: dw,
        height: dh,
        data: out,
    }
}

/// Fast Otsu global threshold (0..=255). Pixels strictly below threshold are ink.
pub fn otsu_threshold(gray: &GrayImage) -> u8 {
    let mut hist = [0u64; 256];
    for &p in &gray.data {
        hist[p as usize] += 1;
    }
    let total = gray.data.len() as f64;
    let mut sum_all = 0.0f64;
    for (i, &c) in hist.iter().enumerate() {
        sum_all += i as f64 * c as f64;
    }
    let mut sum_b = 0.0f64;
    let mut w_b = 0.0f64;
    let mut best_var = -1.0f64;
    let mut best_t = 128u8;
    for (t, &c) in hist.iter().enumerate() {
        w_b += c as f64;
        if w_b == 0.0 {
            continue;
        }
        let w_f = total - w_b;
        if w_f == 0.0 {
            break;
        }
        sum_b += t as f64 * c as f64;
        let m_b = sum_b / w_b;
        let m_f = (sum_all - sum_b) / w_f;
        let between = w_b * w_f * (m_b - m_f) * (m_b - m_f);
        if between > best_var {
            best_var = between;
            best_t = t as u8;
        }
    }
    best_t
}

/// Integral-image Sauvola adaptive binarization (O(W*H), parallelized per row).
/// Falls back cleanly to Otsu on near-binary pages (e.g. rasterized CCITT scans).
pub fn sauvola_binarize(gray: &GrayImage, window: usize, k: f64) -> BinaryImage {
    let w = gray.width;
    let h = gray.height;

    // Fast path: check if image is already essentially binary (e.g., 98%+ near 0 or 255).
    let sample_step = (gray.data.len() / 50_000).max(1);
    let mut extremes = 0usize;
    let mut sampled = 0usize;
    let mut i = 0;
    while i < gray.data.len() {
        let p = gray.data[i];
        if p <= 20 || p >= 235 {
            extremes += 1;
        }
        sampled += 1;
        i += sample_step;
    }
    if sampled > 0 && extremes * 100 >= sampled * 97 {
        let thr = otsu_threshold(gray).clamp(96, 180);
        let mut data = vec![0u8; w * h];
        data.par_iter_mut()
            .zip(gray.data.par_iter())
            .for_each(|(d, &p)| {
                *d = if p < thr { 1 } else { 0 };
            });
        return BinaryImage { width: w, height: h, data };
    }

    let iw = w + 1;
    let mut sum = vec![0u64; (w + 1) * (h + 1)];
    let mut sum_sq = vec![0u64; (w + 1) * (h + 1)];
    for y in 0..h {
        let mut row_s = 0u64;
        let mut row_sq = 0u64;
        let g_row = &gray.data[y * w..(y + 1) * w];
        let prev = y * iw;
        let curr = (y + 1) * iw;
        for x in 0..w {
            let v = g_row[x] as u64;
            row_s += v;
            row_sq += v * v;
            sum[curr + x + 1] = sum[prev + x + 1] + row_s;
            sum_sq[curr + x + 1] = sum_sq[prev + x + 1] + row_sq;
        }
    }

    let half = window / 2;
    let mut out = vec![0u8; w * h];
    out.par_chunks_mut(w).enumerate().for_each(|(y, dst)| {
        let y0 = y.saturating_sub(half);
        let y1 = (y + half + 1).min(h);
        let g_row = &gray.data[y * w..(y + 1) * w];
        for (x, d) in dst.iter_mut().enumerate() {
            let x0 = x.saturating_sub(half);
            let x1 = (x + half + 1).min(w);
            let area = ((x1 - x0) * (y1 - y0)) as f64;
            let s = (sum[y1 * iw + x1] + sum[y0 * iw + x0] - sum[y1 * iw + x0] - sum[y0 * iw + x1]) as f64;
            let sq = (sum_sq[y1 * iw + x1] + sum_sq[y0 * iw + x0]
                - sum_sq[y1 * iw + x0]
                - sum_sq[y0 * iw + x1]) as f64;
            let mean = s / area;
            let var = (sq / area - mean * mean).max(0.0);
            let std = var.sqrt();
            let thr = mean * (1.0 + k * (std / 128.0 - 1.0));
            *d = if (g_row[x] as f64) < thr { 1 } else { 0 };
        }
    });
    BinaryImage {
        width: w,
        height: h,
        data: out,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn otsu_separates_bimodal() {
        let mut data = vec![240u8; 100 * 100];
        for i in 0..3000 {
            data[i] = 20;
        }
        let g = GrayImage {
            width: 100,
            height: 100,
            data,
        };
        let t = otsu_threshold(&g);
        assert!(t >= 20 && t < 240, "unexpected otsu threshold {t}");
    }

    #[test]
    fn sauvola_handles_uneven_lighting() {
        let w = 128;
        let h = 64;
        let mut data = vec![0u8; w * h];
        for y in 0..h {
            for x in 0..w {
                let bg = (120 + (x * 120 / w)) as u8;
                data[y * w + x] = if (y == 20 || y == 40) && x > 10 && x < 118 {
                    bg.saturating_sub(95)
                } else {
                    bg
                };
            }
        }
        let g = GrayImage { width: w, height: h, data };
        let b = sauvola_binarize(&g, 21, 0.15);
        assert_eq!(b.get(30, 20), 1);
        assert_eq!(b.get(100, 40), 1);
        assert_eq!(b.get(30, 30), 0);
        assert_eq!(b.get(100, 10), 0);
    }

    #[test]
    fn skew_estimation_and_deskew() {
        let w = 800;
        let h = 600;
        let mut img = BinaryImage::new(w, h);
        let angle = 1.2_f64;
        let slope = angle.to_radians().tan();
        for base_y in [120.0, 140.0, 160.0, 180.0, 200.0, 320.0, 340.0, 360.0, 380.0, 400.0] {
            for x in 60..740 {
                let y = (base_y + (x as f64 - 400.0) * slope).round() as i32;
                for dy in 0..2 {
                    if y + dy >= 0 && (y + dy) < h as i32 {
                        img.set(x, (y + dy) as usize, 1);
                    }
                }
            }
        }
        let est = img.estimate_skew_deg();
        assert!(
            (est - angle).abs() < 0.25,
            "expected skew ~{angle}, got {est}"
        );
        let leveled = img.deskew(est);
        let after = leveled.estimate_skew_deg();
        assert!(after.abs() < 0.2, "residual skew too large: {after}");
    }
}
