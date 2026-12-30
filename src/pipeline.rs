use crate::image::load_image_binary;
use crate::musicxml::{write_musicxml, write_mxl};
use crate::pdf::{extract_pdf_pages, parse_page_range};
use crate::rhythm::{infer_logical_parts, solve_score, DEFAULT_DIVISIONS};
use crate::segment::{segment_systems, DetectedSystem};
use crate::staff::{detect_staves, remove_staff_lines};
use crate::symbols::recognize_measure;
use crate::types::{RawMeasureContent, Score, StageTimings, SymbolStats};
use anyhow::{bail, Result};
use rayon::prelude::*;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

static TMP_DIR_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone)]
pub struct PipelineConfig {
    pub input: PathBuf,
    pub pages: Option<String>,
    pub output: PathBuf,
    pub mxl_output: Option<PathBuf>,
    pub dpi: u32,
    pub keep_600dpi: bool,
    pub skip_deskew: bool,
    pub verbose: bool,
}

struct PageResult {
    page_index: usize,
    preprocess_ms: f64,
    staff_ms: f64,
    segment_ms: f64,
    recognize_ms: f64,
    total_ms: f64,
    skew_deg: f64,
    systems: Vec<DetectedSystem>,
    raw_measures: Vec<RawMeasureContent>,
}

pub fn run_pipeline(cfg: &PipelineConfig) -> Result<Score> {
    let t_start = Instant::now();
    let mut timings = StageTimings::default();

    let ext = cfg
        .input
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    let seq = TMP_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_dir =
        std::env::temp_dir().join(format!("faster-audiveris-{}-{seq}", std::process::id()));

    let t_extract = Instant::now();
    let page_paths: Vec<(usize, PathBuf)> = if ext == "pdf" {
        let pages = if let Some(ref spec) = cfg.pages {
            parse_page_range(spec)?
        } else {
            vec![1]
        };
        let extracted = extract_pdf_pages(&cfg.input, &pages, cfg.dpi, &tmp_dir)?;
        extracted
            .into_iter()
            .map(|e| (e.page_number, e.path))
            .collect()
    } else {
        vec![(1, cfg.input.clone())]
    };
    timings.extract_ms = t_extract.elapsed().as_secs_f64() * 1000.0;

    if page_paths.is_empty() {
        bail!("No input pages to process");
    }

    // Parallel page processing across all CPU cores!
    let mut page_results: Vec<PageResult> = page_paths
        .par_iter()
        .enumerate()
        .map(|(page_idx, (page_num, path))| -> Result<PageResult> {
            let tp0 = Instant::now();
            let bin_raw = load_image_binary(path, !cfg.keep_600dpi)?;
            let (bin, skew_deg) = if cfg.skip_deskew {
                (bin_raw, 0.0)
            } else {
                let deg = bin_raw.estimate_skew_deg();
                let leveled = bin_raw.deskew(deg);
                (leveled, deg)
            };
            let preprocess_ms = tp0.elapsed().as_secs_f64() * 1000.0;

            let ts0 = Instant::now();
            let staves = detect_staves(&bin);
            let nostaff = remove_staff_lines(&bin, &staves);
            let staff_ms = ts0.elapsed().as_secs_f64() * 1000.0;

            let tseg0 = Instant::now();
            let systems = segment_systems(&bin, staves);
            let segment_ms = tseg0.elapsed().as_secs_f64() * 1000.0;

            // Parallelize symbol recognition over all (system, staff, measure) cells!
            let trec0 = Instant::now();
            let mut tasks: Vec<(usize, usize, usize, f32, f32)> = Vec::new();
            for (sys_i, sys) in systems.iter().enumerate() {
                for st_i in 0..sys.staves.len() {
                    let st = &sys.staves[st_i];
                    let top_pad = if st_i == 0 {
                        st.interline * 4.2
                    } else {
                        let gap = (st.y_top() - sys.staves[st_i - 1].y_bottom()).max(st.interline * 2.0);
                        (gap * 0.5).min(st.interline * 4.2)
                    };
                    let bot_pad = if st_i + 1 == sys.staves.len() {
                        st.interline * 4.2
                    } else {
                        let gap = (sys.staves[st_i + 1].y_top() - st.y_bottom()).max(st.interline * 2.0);
                        (gap * 0.5).min(st.interline * 4.2)
                    };
                    for m_i in 0..sys.measures.len() {
                        tasks.push((sys_i, st_i, m_i, top_pad, bot_pad));
                    }
                }
            }

            let is_opening_page = page_idx == 0;
            let raw_measures: Vec<RawMeasureContent> = tasks
                .par_iter()
                .map(|&(sys_i, st_i, m_i, top_pad, bot_pad)| {
                    let sys = &systems[sys_i];
                    let st = &sys.staves[st_i];
                    let mbox = &sys.measures[m_i];
                    let slot_idx = sys.staff_slots.get(st_i).copied().unwrap_or(st_i);
                    recognize_measure(
                        &nostaff,
                        &bin,
                        page_idx,
                        sys_i,
                        st,
                        slot_idx,
                        mbox,
                        0, // assigned sequentially after page gather
                        is_opening_page && sys_i == 0,
                        top_pad,
                        bot_pad,
                        None,
                    )
                })
                .collect();
            let recognize_ms = trec0.elapsed().as_secs_f64() * 1000.0;
            let total_ms = tp0.elapsed().as_secs_f64() * 1000.0;

            if cfg.verbose {
                let meas_summary: Vec<String> = systems
                    .iter()
                    .map(|s| format!("sys#{}: {}st/{}m", s.index + 1, s.staves.len(), s.measures.len()))
                    .collect();
                eprintln!(
                    "[page #{page_num}] skew={skew_deg:+.3}deg, size={}x{}, {} ({total_ms:.1} ms)",
                    bin.width,
                    bin.height,
                    meas_summary.join(", ")
                );
                for sys in &systems {
                    let st_info: Vec<String> = sys
                        .staves
                        .iter()
                        .enumerate()
                        .map(|(si, st)| {
                            let slot = sys.staff_slots.get(si).copied().unwrap_or(si);
                            let c0 = raw_measures
                                .iter()
                                .find(|rm| rm.system_index == sys.index && rm.staff_in_system == slot && rm.measure_in_system == 0)
                                .map(|rm| {
                                    rm.clefs
                                        .iter()
                                        .map(|c| format!("{}{}", c.clef.default_name().chars().next().unwrap_or('?'), if c.is_cue { "*" } else { "" }))
                                        .collect::<Vec<_>>()
                                        .join("+")
                                })
                                .unwrap_or_default();
                            format!("s{slot}[{:.0}..{:.0} sp={:.1} {c0}]", st.y_top(), st.y_bottom(), st.interline)
                        })
                        .collect();
                    eprintln!("  sys#{}: {}", sys.index + 1, st_info.join(" "));
                }
            }

            Ok(PageResult {
                page_index: page_idx,
                preprocess_ms,
                staff_ms,
                segment_ms,
                recognize_ms,
                total_ms,
                skew_deg,
                systems,
                raw_measures,
            })
        })
        .collect::<Result<Vec<_>>>()?;

    // Clean up temporary PDF rasterization dir
    let _ = fs::remove_dir_all(&tmp_dir);

    page_results.sort_by_key(|p| p.page_index);
    for p in &page_results {
        timings.preprocess_ms = timings.preprocess_ms.max(p.preprocess_ms);
        timings.staff_detect_ms = timings.staff_detect_ms.max(p.staff_ms);
        timings.segment_ms = timings.segment_ms.max(p.segment_ms);
        timings.recognize_ms = timings.recognize_ms.max(p.recognize_ms);
        timings.per_page_ms.push(p.total_ms);
    }

    // Assign continuous global measure numbers across all pages & systems.
    let t_solve = Instant::now();
    let mut global_measure_cursor = 0usize;
    let mut systems_detected = 0usize;
    let mut staves_detected = 0usize;
    let mut raw_barlines = 0usize;
    let mut all_raw: Vec<RawMeasureContent> = Vec::new();
    let mut brace_votes: Vec<usize> = Vec::new();
    let mut max_staves_per_system = 0usize;

    for pr in page_results {
        let mut sys_offsets: Vec<usize> = Vec::with_capacity(pr.systems.len());
        for sys in &pr.systems {
            systems_detected += 1;
            staves_detected += sys.staves.len();
            raw_barlines += sys.barlines.len();
            for (si, st) in sys.staves.iter().enumerate() {
                let slot = sys.staff_slots.get(si).copied().unwrap_or(si);
                if slot + 1 > max_staves_per_system {
                    max_staves_per_system = slot + 1;
                    brace_votes.resize(max_staves_per_system, 0);
                }
                if st.brace_to_next {
                    brace_votes[slot] += 1;
                }
            }
            sys_offsets.push(global_measure_cursor);
            global_measure_cursor += sys.measures.len();
        }
        let _ = pr.skew_deg;
        for mut rm in pr.raw_measures {
            rm.global_measure = sys_offsets[rm.system_index] + rm.measure_in_system + 1;
            all_raw.push(rm);
        }
    }

    let mut stats = SymbolStats {
        raw_barlines,
        ..Default::default()
    };

    let part_defs = infer_logical_parts(max_staves_per_system, &brace_votes, &all_raw);
    let parts = solve_score(&part_defs, &all_raw, global_measure_cursor, &mut stats);
    timings.solve_ms = t_solve.elapsed().as_secs_f64() * 1000.0;

    let title = cfg
        .input
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Score")
        .to_string();

    let mut score = Score {
        title,
        divisions: DEFAULT_DIVISIONS,
        parts,
        pages_processed: page_paths.len(),
        systems_detected,
        staves_detected,
        raw_measures_detected: global_measure_cursor,
        timings,
        symbol_stats: stats,
    };

    let t_exp = Instant::now();
    write_output(&score, &cfg.output)?;
    if let Some(ref mxl) = cfg.mxl_output {
        write_mxl(&score, mxl)?;
    }
    score.timings.export_ms = t_exp.elapsed().as_secs_f64() * 1000.0;
    score.timings.total_ms = t_start.elapsed().as_secs_f64() * 1000.0;

    Ok(score)
}

fn write_output(score: &Score, path: &Path) -> Result<()> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if ext == "mxl" {
        write_mxl(score, path)
    } else {
        write_musicxml(score, path)
    }
}
