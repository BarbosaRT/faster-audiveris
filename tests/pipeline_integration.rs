use faster_audiveris::benchmark::analyze_musicxml_file;
use faster_audiveris::pipeline::{run_pipeline, PipelineConfig};
use faster_audiveris::types::Score;
use std::fs;
use std::path::{Path, PathBuf};

fn write_pbm_p4(path: &Path, width: usize, height: usize, ink: &[u8]) {
    let row_bytes = width.div_ceil(8);
    let mut out = format!("P4\n{width} {height}\n").into_bytes();
    out.resize(out.len() + row_bytes * height, 0);
    let header_len = out.len() - row_bytes * height;
    for y in 0..height {
        for x in 0..width {
            if ink[y * width + x] != 0 {
                out[header_len + y * row_bytes + (x >> 3)] |= 1 << (7 - (x & 7));
            }
        }
    }
    fs::write(path, out).expect("write PBM fixture");
}

fn draw_rect(ink: &mut [u8], w: usize, h: usize, x0: usize, y0: usize, x1: usize, y1: usize) {
    for y in y0..=y1.min(h - 1) {
        for x in x0..=x1.min(w - 1) {
            ink[y * w + x] = 1;
        }
    }
}

fn draw_ellipse(ink: &mut [u8], w: usize, h: usize, cx: f32, cy: f32, rx: f32, ry: f32) {
    let x0 = (cx - rx).floor().max(0.0) as usize;
    let x1 = (cx + rx).ceil().min(w as f32 - 1.0) as usize;
    let y0 = (cy - ry).floor().max(0.0) as usize;
    let y1 = (cy + ry).ceil().min(h as f32 - 1.0) as usize;
    for y in y0..=y1 {
        for x in x0..=x1 {
            let dx = (x as f32 - cx) / rx;
            let dy = (y as f32 - cy) / ry;
            if dx * dx + dy * dy <= 1.0 {
                ink[y * w + x] = 1;
            }
        }
    }
}

fn temp_test_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("faster-audiveris-it-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp test dir");
    dir
}

#[test]
fn synthetic_five_staff_score_roundtrips_cleanly() {
    let dir = temp_test_dir("synth5");
    let pbm = dir.join("score.pbm");
    let xml_out = dir.join("score.musicxml");
    let mxl_out = dir.join("score.mxl");

    let w = 1400usize;
    let h = 900usize;
    let mut ink = vec![0u8; w * h];

    // 3 string staves (sp=12) + 2 piano staves (sp=16)
    let tops = [90usize, 190, 290, 420, 560];
    let sps = [12usize, 12, 12, 16, 16];
    for (&ty, &sp) in tops.iter().zip(sps.iter()) {
        for l in 0..5 {
            let y = ty + l * sp;
            draw_rect(&mut ink, w, h, 140, y, 1260, y + 1);
        }
    }
    // Connecting barline + 3 measure barlines + closing barline (4 measures total)
    let y_end = 560 + 4 * 16 + 1;
    for bx in [140usize, 460, 740, 1020, 1259] {
        draw_rect(&mut ink, w, h, bx, 90, bx + 1, y_end);
    }
    // Draw a few beamed eighth notes in staff 0 measure 2
    for (i, sx) in [540usize, 595, 650].iter().enumerate() {
        let cy = (90 + 3 * 12) as f32 - (i as f32 * 6.0);
        draw_ellipse(&mut ink, w, h, *sx as f32 - 7.0, cy, 7.0, 5.0);
        draw_rect(&mut ink, w, h, *sx, 80, *sx + 1, cy as usize + 2);
    }
    draw_rect(&mut ink, w, h, 540, 78, 651, 82);

    write_pbm_p4(&pbm, w, h, &ink);

    let cfg = PipelineConfig {
        input: pbm,
        pages: None,
        output: xml_out.clone(),
        mxl_output: Some(mxl_out.clone()),
        dpi: 300,
        keep_600dpi: false,
        skip_deskew: false,
        verbose: false,
    };
    let score: Score = run_pipeline(&cfg).expect("run pipeline on synthetic PBM");
    assert_eq!(score.pages_processed, 1);
    assert_eq!(score.systems_detected, 1);
    assert_eq!(score.staves_detected, 5);
    assert_eq!(score.raw_measures_detected, 4);

    let m_xml = analyze_musicxml_file(&xml_out, "synth-xml").expect("analyze musicxml");
    let m_mxl = analyze_musicxml_file(&mxl_out, "synth-mxl").expect("analyze mxl");
    assert_eq!(m_xml.xml_version, "4.0.3");
    assert_eq!(m_xml.measures_per_part, 4);
    assert_eq!(m_xml.valid_measures, m_xml.total_part_measures);
    assert_eq!(m_xml.invalid_measures, 0);
    assert_eq!(m_xml.duration_type_mismatches, 0);
    assert_eq!(m_xml.unclosed_wedges, 0);
    assert_eq!(m_mxl.notes, m_xml.notes);
    assert_eq!(m_mxl.beams, m_xml.beams);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn d667_p17_18_fixture_regression_if_present() {
    let pdf = Path::new("fixtures/d667_scan.pdf");
    if !pdf.exists() {
        eprintln!("skipping d667_p17_18_fixture_regression_if_present: fixtures/ not present");
        return;
    }
    let dir = temp_test_dir("d667");
    let xml_out = dir.join("d667_p17_18.musicxml");
    let cfg = PipelineConfig {
        input: pdf.to_path_buf(),
        pages: Some("17-18".to_string()),
        output: xml_out.clone(),
        mxl_output: None,
        dpi: 300,
        keep_600dpi: false,
        skip_deskew: false,
        verbose: false,
    };
    let score = run_pipeline(&cfg).expect("run pipeline on D.667 p.17-18");
    assert_eq!(score.systems_detected, 8);
    assert_eq!(score.staves_detected, 40);
    assert_eq!(score.raw_measures_detected, 32);
    assert_eq!(score.parts.len(), 4);
    assert_eq!(score.parts[0].name, "Violin");
    assert_eq!(score.parts[1].name, "Viola");
    assert_eq!(score.parts[2].name, "Violoncello");
    assert_eq!(score.parts[3].name, "Piano");

    let metrics = analyze_musicxml_file(&xml_out, "d667").expect("analyze d667 output");
    assert_eq!(metrics.valid_measures, 128);
    assert_eq!(metrics.invalid_measures, 0);
    assert_eq!(metrics.duration_type_mismatches, 0);
    assert_eq!(metrics.unclosed_wedges, 0);
    // Verify Piano LH m.1 inline treble clef was emitted (8 clef tags total instead of 7)
    assert!(metrics.clef_tags >= 8, "expected inline G2 clef in Piano LH m.1, got {}", metrics.clef_tags);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
#[ignore = "runs 10-page scan; invoke with `cargo test --release -- --ignored`"]
fn d667_p17_26_all_200_staves_if_present() {
    let pdf = Path::new("fixtures/d667_scan.pdf");
    if !pdf.exists() {
        eprintln!("skipping d667_p17_26_all_200_staves_if_present: fixtures/ not present");
        return;
    }
    let dir = temp_test_dir("d667_10pg");
    let mxl_out = dir.join("d667_p17_26.mxl");
    let cfg = PipelineConfig {
        input: pdf.to_path_buf(),
        pages: Some("17-26".to_string()),
        output: mxl_out,
        mxl_output: None,
        dpi: 300,
        keep_600dpi: false,
        skip_deskew: false,
        verbose: false,
    };
    let score = run_pipeline(&cfg).expect("run pipeline on D.667 p.17-26");
    assert_eq!(score.systems_detected, 40);
    assert_eq!(score.staves_detected, 200);
    let _ = fs::remove_dir_all(&dir);
}
