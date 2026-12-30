use anyhow::{bail, Context, Result};
use quick_xml::events::Event;
use quick_xml::Reader;
use serde::Serialize;
use std::collections::HashMap;
use std::fs::File;
use std::io::Read;
use std::path::Path;
use zip::ZipArchive;

#[derive(Debug, Clone, Default, Serialize)]
pub struct MusicXmlMetrics {
    pub label: String,
    pub xml_version: String,
    pub parts: usize,
    pub part_names: Vec<String>,
    pub total_staves: usize,
    pub measures_per_part: usize,
    pub total_part_measures: usize,
    pub valid_measures: usize,
    pub invalid_measures: usize,
    pub duration_validity_pct: f64,
    pub notes: usize,
    pub rests: usize,
    pub chords: usize,
    pub beams: usize,
    pub secondary_beams: usize,
    pub accidentals: usize,
    pub dots: usize,
    pub trills: usize,
    pub dynamics: usize,
    pub wedges: usize,
    pub unclosed_wedges: usize,
    pub slurs: usize,
    pub articulations: usize,
    pub tuplets: usize,
    pub duration_type_mismatches: usize,
    pub clef_tags: usize,
    pub key_changes: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct BenchmarkComparison {
    pub ours: MusicXmlMetrics,
    pub baseline: MusicXmlMetrics,
    pub our_wall_ms: f64,
    pub baseline_wall_ms: f64,
    pub speedup_ratio: f64,
}

pub fn analyze_musicxml_file(path: &Path, label: &str) -> Result<MusicXmlMetrics> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let xml = if ext == "mxl" {
        let file = File::open(path).with_context(|| format!("Open MXL {}", path.display()))?;
        let mut archive = ZipArchive::new(file)?;
        let mut target_name = None;
        for i in 0..archive.len() {
            let f = archive.by_index(i)?;
            let name = f.name().to_string();
            if name.ends_with(".xml") && !name.starts_with("META-INF/") {
                target_name = Some(name);
                break;
            }
        }
        let name = target_name.context("No score XML inside MXL archive")?;
        let mut entry = archive.by_name(&name)?;
        let mut s = String::new();
        entry.read_to_string(&mut s)?;
        s
    } else {
        std::fs::read_to_string(path)?
    };
    analyze_musicxml_str(&xml, label)
}

pub fn analyze_musicxml_str(xml: &str, label: &str) -> Result<MusicXmlMetrics> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(true);
    let mut metrics = MusicXmlMetrics {
        label: label.to_string(),
        ..Default::default()
    };

    let mut stack: Vec<String> = Vec::new();
    let mut buf = Vec::new();

    let mut in_part_list_name = false;
    let mut cur_part_staves = 1usize;
    let mut cur_part_measures = 0usize;
    let mut div = 1i64;
    let mut beats = 4i64;
    let mut beat_type = 4i64;
    let mut cursor = 0i64;
    let mut max_cursor = 0i64;
    let mut voice_end: HashMap<String, i64> = HashMap::new();

    // Per-note scratch state
    let mut in_note = false;
    let mut note_is_chord = false;
    let mut note_is_grace = false;
    let mut note_is_rest = false;
    let mut note_is_whole_meas_rest = false;
    let mut note_dur = 0i64;
    let mut note_type = String::new();
    let mut note_dots = 0u32;
    let mut note_actual: Option<i64> = None;
    let mut note_normal: Option<i64> = None;
    let mut note_voice = String::from("1");
    let mut cur_text_tag = String::new();
    let mut part_keys_seen = 0usize;
    let mut open_wedges = 0isize;

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => {
                let tag = String::from_utf8_lossy(e.name().as_ref()).to_string();
                if tag == "score-partwise" {
                    for a in e.attributes().flatten() {
                        if a.key.as_ref() == b"version" {
                            metrics.xml_version =
                                String::from_utf8_lossy(&a.value).to_string();
                        }
                    }
                } else if tag == "part-name" && stack.iter().any(|s| s == "part-list") {
                    in_part_list_name = true;
                } else if tag == "part" {
                    metrics.parts += 1;
                    cur_part_staves = 1;
                    cur_part_measures = 0;
                    div = 1;
                    beats = 4;
                    beat_type = 4;
                    part_keys_seen = 0;
                } else if tag == "measure" {
                    cur_part_measures += 1;
                    metrics.total_part_measures += 1;
                    cursor = 0;
                    max_cursor = 0;
                    voice_end.clear();
                } else if tag == "note" {
                    in_note = true;
                    note_is_chord = false;
                    note_is_grace = false;
                    note_is_rest = false;
                    note_is_whole_meas_rest = false;
                    note_dur = 0;
                    note_type.clear();
                    note_dots = 0;
                    note_actual = None;
                    note_normal = None;
                    note_voice = "1".to_string();
                } else if tag == "rest" && in_note {
                    note_is_rest = true;
                    for a in e.attributes().flatten() {
                        if a.key.as_ref() == b"measure" && a.value.as_ref() == b"yes" {
                            note_is_whole_meas_rest = true;
                        }
                    }
                    metrics.rests += 1;
                } else if tag == "beam" {
                    metrics.beams += 1;
                    for a in e.attributes().flatten() {
                        if a.key.as_ref() == b"number" {
                            if let Ok(n) = String::from_utf8_lossy(&a.value).parse::<u8>() {
                                if n >= 2 {
                                    metrics.secondary_beams += 1;
                                }
                            }
                        }
                    }
                } else if tag == "accidental" {
                    metrics.accidentals += 1;
                } else if tag == "dynamics" {
                    metrics.dynamics += 1;
                } else if tag == "articulations" {
                    metrics.articulations += 1;
                } else if tag == "clef" {
                    metrics.clef_tags += 1;
                } else if tag == "key" {
                    if part_keys_seen > 0 {
                        metrics.key_changes += 1;
                    }
                    part_keys_seen += 1;
                } else if tag == "trill-mark" {
                    metrics.trills += 1;
                } else if tag == "slur" {
                    metrics.slurs += 1;
                } else if tag == "wedge" {
                    metrics.wedges += 1;
                    for a in e.attributes().flatten() {
                        if a.key.as_ref() == b"type" {
                            match a.value.as_ref() {
                                b"crescendo" | b"diminuendo" => open_wedges += 1,
                                b"stop" => open_wedges = (open_wedges - 1).max(0),
                                _ => {}
                            }
                        }
                    }
                } else if tag == "tuplet" || tag == "time-modification" {
                    metrics.tuplets += 1;
                }
                cur_text_tag = tag.clone();
                stack.push(tag);
            }
            Ok(Event::Empty(e)) => {
                let tag = String::from_utf8_lossy(e.name().as_ref()).to_string();
                match tag.as_str() {
                    "chord" if in_note => {
                        note_is_chord = true;
                        metrics.chords += 1;
                    }
                    "grace" if in_note => {
                        note_is_grace = true;
                    }
                    "rest" if in_note => {
                        note_is_rest = true;
                        for a in e.attributes().flatten() {
                            if a.key.as_ref() == b"measure" && a.value.as_ref() == b"yes" {
                                note_is_whole_meas_rest = true;
                            }
                        }
                        metrics.rests += 1;
                    }
                    "dot" => {
                        metrics.dots += 1;
                        if in_note {
                            note_dots += 1;
                        }
                    }
                    "trill-mark" => metrics.trills += 1,
                    "slur" => metrics.slurs += 1,
                    "wedge" => {
                        metrics.wedges += 1;
                        for a in e.attributes().flatten() {
                            if a.key.as_ref() == b"type" {
                                match a.value.as_ref() {
                                    b"crescendo" | b"diminuendo" => open_wedges += 1,
                                    b"stop" => open_wedges = (open_wedges - 1).max(0),
                                    _ => {}
                                }
                            }
                        }
                    }
                    "dynamics" => metrics.dynamics += 1,
                    _ => {}
                }
            }
            Ok(Event::Text(t)) => {
                let txt = t.unescape().unwrap_or_default().to_string();
                if in_part_list_name {
                    metrics.part_names.push(txt);
                } else if in_note {
                    match cur_text_tag.as_str() {
                        "duration" => {
                            if let Ok(v) = txt.parse::<i64>() {
                                note_dur = v;
                            }
                        }
                        "type" => note_type = txt,
                        "actual-notes" => {
                            if let Ok(v) = txt.parse::<i64>() {
                                note_actual = Some(v.max(1));
                            }
                        }
                        "normal-notes" => {
                            if let Ok(v) = txt.parse::<i64>() {
                                note_normal = Some(v.max(1));
                            }
                        }
                        "voice" => note_voice = txt,
                        _ => {}
                    }
                } else if stack.iter().any(|s| s == "attributes") {
                    match cur_text_tag.as_str() {
                        "divisions" => {
                            if let Ok(v) = txt.parse::<i64>() {
                                div = v.max(1);
                            }
                        }
                        "beats" => {
                            if let Ok(v) = txt.parse::<i64>() {
                                beats = v.max(1);
                            }
                        }
                        "beat-type" => {
                            if let Ok(v) = txt.parse::<i64>() {
                                beat_type = v.max(1);
                            }
                        }
                        "staves" => {
                            if let Ok(v) = txt.parse::<usize>() {
                                cur_part_staves = v.max(1);
                            }
                        }
                        _ => {}
                    }
                } else if cur_text_tag == "duration" {
                    if let Ok(v) = txt.parse::<i64>() {
                        if stack.iter().any(|s| s == "backup") {
                            cursor -= v;
                        } else if stack.iter().any(|s| s == "forward") {
                            cursor += v;
                            max_cursor = max_cursor.max(cursor);
                        }
                    }
                }
            }
            Ok(Event::End(e)) => {
                let tag = String::from_utf8_lossy(e.name().as_ref()).to_string();
                if tag == "part-name" {
                    in_part_list_name = false;
                } else if tag == "part" {
                    metrics.total_staves += cur_part_staves;
                    if metrics.measures_per_part == 0 {
                        metrics.measures_per_part = cur_part_measures;
                    }
                    metrics.unclosed_wedges += open_wedges.max(0) as usize;
                    open_wedges = 0;
                } else if tag == "note" {
                    if !note_is_rest {
                        metrics.notes += 1;
                    }
                    if !note_is_grace && !note_is_whole_meas_rest && !note_type.is_empty() {
                        if let Some(exp) = expected_note_ticks(div, &note_type, note_dots, note_actual, note_normal) {
                            if exp != note_dur {
                                metrics.duration_type_mismatches += 1;
                            }
                        }
                    }
                    if !note_is_chord && !note_is_grace {
                        cursor += note_dur;
                        let entry = voice_end.entry(note_voice.clone()).or_insert(0);
                        if cursor > *entry {
                            *entry = cursor;
                        }
                        max_cursor = max_cursor.max(cursor);
                    }
                    in_note = false;
                } else if tag == "measure" {
                    let expected = div * 4 * beats / beat_type;
                    let all_voices_ok = !voice_end.is_empty()
                        && voice_end.values().all(|&ve| ve == expected)
                        && max_cursor == expected;
                    if all_voices_ok {
                        metrics.valid_measures += 1;
                    } else {
                        metrics.invalid_measures += 1;
                    }
                }
                stack.pop();
                cur_text_tag = stack.last().cloned().unwrap_or_default();
            }
            Ok(Event::Eof) => break,
            Err(e) => bail!("XML parse error in {label}: {e}"),
            _ => {}
        }
        buf.clear();
    }

    metrics.duration_validity_pct = if metrics.total_part_measures > 0 {
        100.0 * metrics.valid_measures as f64 / metrics.total_part_measures as f64
    } else {
        0.0
    };
    Ok(metrics)
}

pub fn print_comparison(cmp: &BenchmarkComparison) {
    println!("\n=== Benchmark vs Baseline ({}) ===", cmp.baseline.label);
    println!(
        "{:<28} {:>22} {:>22}",
        "Metric", cmp.baseline.label, cmp.ours.label
    );
    println!("{}", "-".repeat(74));
    println!(
        "{:<28} {:>20.2} s {:>20.3} s",
        "Wall time",
        cmp.baseline_wall_ms / 1000.0,
        cmp.our_wall_ms / 1000.0
    );
    println!(
        "{:<28} {:>22} {:>21.1}x",
        "Speedup", "1.0x", cmp.speedup_ratio
    );
    println!(
        "{:<28} {:>22} {:>22}",
        "Parts", cmp.baseline.parts, cmp.ours.parts
    );
    println!(
        "{:<28} {:>22} {:>22}",
        "Part names",
        cmp.baseline.part_names.join(","),
        cmp.ours.part_names.join(",")
    );
    println!(
        "{:<28} {:>22} {:>22}",
        "Measures / part", cmp.baseline.measures_per_part, cmp.ours.measures_per_part
    );
    println!(
        "{:<28} {:>22} {:>22}",
        "Logical staves", cmp.baseline.total_staves, cmp.ours.total_staves
    );
    println!(
        "{:<28} {:>17} ({:>4.1}%) {:>17} ({:>4.1}%)",
        "Valid-duration measures",
        format!("{}/{}", cmp.baseline.valid_measures, cmp.baseline.total_part_measures),
        cmp.baseline.duration_validity_pct,
        format!("{}/{}", cmp.ours.valid_measures, cmp.ours.total_part_measures),
        cmp.ours.duration_validity_pct
    );
    println!(
        "{:<28} {:>22} {:>22}",
        "Invalid-duration measures", cmp.baseline.invalid_measures, cmp.ours.invalid_measures
    );
    println!(
        "{:<28} {:>22} {:>22}",
        "Duration/type mismatches", cmp.baseline.duration_type_mismatches, cmp.ours.duration_type_mismatches
    );
    println!(
        "{:<28} {:>22} {:>22}",
        "Secondary+ beams (>=2)", cmp.baseline.secondary_beams, cmp.ours.secondary_beams
    );
    println!(
        "{:<28} {:>22} {:>22}",
        "Unclosed wedges", cmp.baseline.unclosed_wedges, cmp.ours.unclosed_wedges
    );
    println!(
        "{:<28} {:>22} {:>22}",
        "Notes (incl. chord tones)", cmp.baseline.notes, cmp.ours.notes
    );
    println!(
        "{:<28} {:>22} {:>22}",
        "Chords (<chord/>)", cmp.baseline.chords, cmp.ours.chords
    );
    println!(
        "{:<28} {:>22} {:>22}",
        "Rests", cmp.baseline.rests, cmp.ours.rests
    );
    println!(
        "{:<28} {:>22} {:>22}",
        "Beams", cmp.baseline.beams, cmp.ours.beams
    );
    println!(
        "{:<28} {:>22} {:>22}",
        "Clef tags (incl. changes)", cmp.baseline.clef_tags, cmp.ours.clef_tags
    );
    println!(
        "{:<28} {:>22} {:>22}",
        "Accidentals", cmp.baseline.accidentals, cmp.ours.accidentals
    );
    println!(
        "{:<28} {:>22} {:>22}",
        "Dots", cmp.baseline.dots, cmp.ours.dots
    );
    println!(
        "{:<28} {:>22} {:>22}",
        "Trill marks", cmp.baseline.trills, cmp.ours.trills
    );
    println!(
        "{:<28} {:>22} {:>22}",
        "Dynamics", cmp.baseline.dynamics, cmp.ours.dynamics
    );
    println!(
        "{:<28} {:>22} {:>22}",
        "Wedges (hairpins)", cmp.baseline.wedges, cmp.ours.wedges
    );
    println!(
        "{:<28} {:>22} {:>22}",
        "Slurs", cmp.baseline.slurs, cmp.ours.slurs
    );
}

fn expected_note_ticks(
    divisions: i64,
    note_type: &str,
    dots: u32,
    actual: Option<i64>,
    normal: Option<i64>,
) -> Option<i64> {
    let whole = divisions * 4;
    let base = match note_type {
        "whole" => whole,
        "half" => whole / 2,
        "quarter" => whole / 4,
        "eighth" => whole / 8,
        "16th" => whole / 16,
        "32nd" => whole / 32,
        "64th" => whole / 64,
        _ => return None,
    };
    let mut ticks = match dots {
        0 => base,
        1 => base * 3 / 2,
        2 => base * 7 / 4,
        _ => base * 15 / 8,
    };
    if let (Some(a), Some(n)) = (actual, normal) {
        if a > 0 && n > 0 {
            ticks = (ticks * n + a / 2) / a;
        }
    }
    Some(ticks)
}
