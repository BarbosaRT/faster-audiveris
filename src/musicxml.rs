use crate::types::{BarlineKind, Score, StemDir};
use anyhow::{Context, Result};
use std::fmt::Write as FmtWrite;
use std::fs::{self, File};
use std::io::Write;
use std::path::Path;
use zip::write::SimpleFileOptions;
use zip::ZipWriter;

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

/// Renders a `Score` to clean MusicXML 4.0.3 (`score-partwise`) string.
pub fn render_musicxml(score: &Score) -> String {
    let mut xml = String::with_capacity(128 * 1024);
    xml.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    xml.push_str("<!DOCTYPE score-partwise PUBLIC \"-//Recordare//DTD MusicXML 4.0 Partwise//EN\" \"http://www.musicxml.org/dtds/partwise.dtd\">\n");
    xml.push_str("<score-partwise version=\"4.0.3\">\n");
    let _ = writeln!(xml, "  <work><work-title>{}</work-title></work>", xml_escape(&score.title));
    xml.push_str("  <identification>\n");
    xml.push_str("    <encoding>\n");
    let _ = writeln!(xml, "      <software>faster-audiveris {}</software>", env!("CARGO_PKG_VERSION"));
    xml.push_str("    </encoding>\n");
    xml.push_str("  </identification>\n");

    xml.push_str("  <part-list>\n");
    for part in &score.parts {
        let _ = writeln!(xml, "    <score-part id=\"{}\">", xml_escape(&part.id));
        let _ = writeln!(xml, "      <part-name>{}</part-name>", xml_escape(&part.name));
        let _ = writeln!(
            xml,
            "      <part-abbreviation>{}</part-abbreviation>",
            xml_escape(&part.abbreviation)
        );
        xml.push_str("    </score-part>\n");
    }
    xml.push_str("  </part-list>\n");

    for part in &score.parts {
        let _ = writeln!(xml, "  <part id=\"{}\">", xml_escape(&part.id));
        for m in &part.measures {
            let _ = writeln!(xml, "    <measure number=\"{}\">", m.number);

            // Emit measure-start attributes (divisions, key, time, staves, leading clefs)
            let leading_clefs: Vec<_> = m.clefs.iter().filter(|&&(_, _, inline)| !inline).collect();
            if m.divisions.is_some()
                || m.key_fifths.is_some()
                || m.time_sig.is_some()
                || (m.number == 1 && part.staves > 1)
                || !leading_clefs.is_empty()
            {
                xml.push_str("      <attributes>\n");
                if let Some(div) = m.divisions {
                    let _ = writeln!(xml, "        <divisions>{div}</divisions>");
                }
                if let Some(fifths) = m.key_fifths {
                    xml.push_str("        <key>\n");
                    let _ = writeln!(xml, "          <fifths>{fifths}</fifths>");
                    xml.push_str("        </key>\n");
                }
                if let Some(ts) = m.time_sig {
                    xml.push_str("        <time>\n");
                    let _ = writeln!(xml, "          <beats>{}</beats>", ts.beats);
                    let _ = writeln!(xml, "          <beat-type>{}</beat-type>", ts.beat_type);
                    xml.push_str("        </time>\n");
                }
                if m.number == 1 && part.staves > 1 {
                    let _ = writeln!(xml, "        <staves>{}</staves>", part.staves);
                }
                for &&(st, clef, _) in &leading_clefs {
                    let (sign, line) = clef.sign_line();
                    if part.staves > 1 {
                        let _ = writeln!(xml, "        <clef number=\"{st}\">");
                    } else {
                        xml.push_str("        <clef>\n");
                    }
                    let _ = writeln!(xml, "          <sign>{sign}</sign>");
                    let _ = writeln!(xml, "          <line>{line}</line>");
                    xml.push_str("        </clef>\n");
                }
                xml.push_str("      </attributes>\n");
            }

            // Emit inline clef changes (e.g. mid-measure treble clef in Piano LH m.1!)
            for &(st, clef, inline) in &m.clefs {
                if inline {
                    let (sign, line) = clef.sign_line();
                    xml.push_str("      <attributes>\n");
                    if part.staves > 1 {
                        let _ = writeln!(xml, "        <clef number=\"{st}\">");
                    } else {
                        xml.push_str("        <clef>\n");
                    }
                    let _ = writeln!(xml, "          <sign>{sign}</sign>");
                    let _ = writeln!(xml, "          <line>{line}</line>");
                    xml.push_str("        </clef>\n");
                    xml.push_str("      </attributes>\n");
                }
            }

            // Emit dynamics
            for &(st, dk) in &m.dynamics {
                xml.push_str("      <direction placement=\"below\">\n");
                xml.push_str("        <direction-type><dynamics>");
                let _ = write!(xml, "<{}/>", dk.xml_tag());
                xml.push_str("</dynamics></direction-type>\n");
                if part.staves > 1 {
                    let _ = writeln!(xml, "        <staff>{st}</staff>");
                }
                xml.push_str("      </direction>\n");
            }

            // Emit wedges (hairpins)
            for &(st, wk) in &m.wedges {
                let wtype = match wk {
                    crate::types::WedgeKind::Crescendo => "crescendo",
                    crate::types::WedgeKind::Diminuendo => "diminuendo",
                };
                xml.push_str("      <direction placement=\"below\">\n");
                let _ = writeln!(xml, "        <direction-type><wedge type=\"{wtype}\"/></direction-type>");
                if part.staves > 1 {
                    let _ = writeln!(xml, "        <staff>{st}</staff>");
                }
                xml.push_str("      </direction>\n");
            }

            // Emit voices separated by exact <backup> elements so cursor always stays aligned!
            for (vi, voice) in m.voices.iter().enumerate() {
                if vi > 0 {
                    let _ = writeln!(
                        xml,
                        "      <backup><duration>{}</duration></backup>",
                        m.expected_ticks
                    );
                }
                for n in &voice.notes {
                    // Emit mid-measure inline clef change right before the first note affected by it!
                    if let Some(inline_clef) = n.clef_before {
                        let (sign, line) = inline_clef.sign_line();
                        xml.push_str("      <attributes>\n");
                        if part.staves > 1 {
                            let _ = writeln!(xml, "        <clef number=\"{}\">", n.staff);
                        } else {
                            xml.push_str("        <clef>\n");
                        }
                        let _ = writeln!(xml, "          <sign>{sign}</sign>");
                        let _ = writeln!(xml, "          <line>{line}</line>");
                        xml.push_str("        </clef>\n");
                        xml.push_str("      </attributes>\n");
                    }
                    xml.push_str("      <note>\n");
                    if n.is_chord_member {
                        xml.push_str("        <chord/>\n");
                    }
                    if let Some(p) = n.pitch {
                        xml.push_str("        <pitch>\n");
                        let _ = writeln!(xml, "          <step>{}</step>", p.step);
                        if p.alter != 0 {
                            let _ = writeln!(xml, "          <alter>{}</alter>", p.alter);
                        }
                        let _ = writeln!(xml, "          <octave>{}</octave>", p.octave);
                        xml.push_str("        </pitch>\n");
                    } else if n.is_whole_measure_rest {
                        xml.push_str("        <rest measure=\"yes\"/>\n");
                    } else {
                        xml.push_str("        <rest/>\n");
                    }
                    let _ = writeln!(xml, "        <duration>{}</duration>", n.duration_ticks);
                    let _ = writeln!(xml, "        <voice>{}</voice>", n.voice);
                    if !n.is_whole_measure_rest {
                        let _ = writeln!(xml, "        <type>{}</type>", n.note_type.xml_name());
                        for _ in 0..n.dots {
                            xml.push_str("        <dot/>\n");
                        }
                    }
                    if let Some(acc) = n.accidental {
                        let _ = writeln!(xml, "        <accidental>{}</accidental>", acc.xml_name());
                    }
                    if let (Some(act), Some(norm)) = (n.tuplet_actual, n.tuplet_normal) {
                        xml.push_str("        <time-modification>\n");
                        let _ = writeln!(xml, "          <actual-notes>{act}</actual-notes>");
                        let _ = writeln!(xml, "          <normal-notes>{norm}</normal-notes>");
                        xml.push_str("        </time-modification>\n");
                    }
                    if n.pitch.is_some() {
                        match n.stem_dir {
                            StemDir::Up => xml.push_str("        <stem>up</stem>\n"),
                            StemDir::Down => xml.push_str("        <stem>down</stem>\n"),
                            StemDir::None => {}
                        }
                    }
                    if part.staves > 1 {
                        let _ = writeln!(xml, "        <staff>{}</staff>", n.staff);
                    }
                    if !n.beam_states.is_empty() {
                        for (bi, bst) in n.beam_states.iter().enumerate() {
                            let _ = writeln!(
                                xml,
                                "        <beam number=\"{}\">{}</beam>",
                                bi + 1,
                                bst.xml_name()
                            );
                        }
                    } else if n.beam_begin {
                        xml.push_str("        <beam number=\"1\">begin</beam>\n");
                    } else if n.beam_continue {
                        xml.push_str("        <beam number=\"1\">continue</beam>\n");
                    } else if n.beam_end {
                        xml.push_str("        <beam number=\"1\">end</beam>\n");
                    }
                    if n.trill
                        || n.staccato
                        || n.accent
                        || n.slur_start
                        || n.slur_stop
                        || n.tuplet_start
                        || n.tuplet_stop
                    {
                        xml.push_str("        <notations>\n");
                        if n.tuplet_stop {
                            xml.push_str("          <tuplet type=\"stop\"/>\n");
                        }
                        if n.tuplet_start {
                            xml.push_str("          <tuplet type=\"start\" bracket=\"yes\"/>\n");
                        }
                        if n.slur_stop {
                            xml.push_str("          <slur type=\"stop\" number=\"1\"/>\n");
                        }
                        if n.slur_start {
                            xml.push_str("          <slur type=\"start\" number=\"1\"/>\n");
                        }
                        if n.trill {
                            xml.push_str("          <ornaments><trill-mark/></ornaments>\n");
                        }
                        if n.staccato || n.accent {
                            xml.push_str("          <articulations>\n");
                            if n.staccato {
                                xml.push_str("            <staccato/>\n");
                            }
                            if n.accent {
                                xml.push_str("            <accent/>\n");
                            }
                            xml.push_str("          </articulations>\n");
                        }
                        xml.push_str("        </notations>\n");
                    }
                    xml.push_str("      </note>\n");
                }
            }

            // Close any hairpin wedges started in this measure so none remain dangling.
            for &(st, _) in &m.wedges {
                xml.push_str("      <direction placement=\"below\">\n");
                xml.push_str("        <direction-type><wedge type=\"stop\"/></direction-type>\n");
                if part.staves > 1 {
                    let _ = writeln!(xml, "        <staff>{st}</staff>");
                }
                xml.push_str("      </direction>\n");
            }

            if m.barline_after != BarlineKind::Regular {
                let style = match m.barline_after {
                    BarlineKind::Double => "light-light",
                    BarlineKind::Final => "light-heavy",
                    BarlineKind::Regular => "regular",
                };
                xml.push_str("      <barline location=\"right\">\n");
                let _ = writeln!(xml, "        <bar-style>{style}</bar-style>");
                xml.push_str("      </barline>\n");
            }
            xml.push_str("    </measure>\n");
        }
        xml.push_str("  </part>\n");
    }

    xml.push_str("</score-partwise>\n");
    xml
}

/// Writes an uncompressed `.musicxml` file.
pub fn write_musicxml(score: &Score, path: &Path) -> Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    let xml = render_musicxml(score);
    fs::write(path, xml).with_context(|| format!("Write MusicXML {}", path.display()))?;
    Ok(())
}

/// Writes a compressed `.mxl` ZIP container with `META-INF/container.xml` and `score.xml`.
pub fn write_mxl(score: &Score, path: &Path) -> Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    let file = File::create(path).with_context(|| format!("Create MXL {}", path.display()))?;
    let mut zip = ZipWriter::new(file);
    let opts = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);

    let container = r#"<?xml version="1.0" encoding="UTF-8"?>
<container>
  <rootfiles>
    <rootfile full-path="score.xml"/>
  </rootfiles>
</container>
"#;
    zip.start_file("META-INF/container.xml", opts)?;
    zip.write_all(container.as_bytes())?;

    let xml = render_musicxml(score);
    zip.start_file("score.xml", opts)?;
    zip.write_all(xml.as_bytes())?;
    zip.finish()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rhythm::{infer_logical_parts, solve_score};
    use crate::types::{BarlineKind, ClefChange, ClefKind, KeySignature, RawMeasureContent, SymbolStats, TimeSignature};

    #[test]
    fn musicxml_roundtrip_parses_cleanly() {
        let raw = vec![RawMeasureContent {
            page_index: 0,
            system_index: 0,
            staff_in_system: 0,
            measure_in_system: 0,
            global_measure: 1,
            x0: 0,
            x1: 300,
            barline_after: BarlineKind::Regular,
            clefs: vec![ClefChange { x: 20, clef: ClefKind::Treble, is_cue: false }],
            key_sig: Some(KeySignature { fifths: -1, canceled_naturals: 0 }),
            time_sig: Some(TimeSignature { beats: 3, beat_type: 4 }),
            noteheads: vec![],
            rests: vec![],
            markings: vec![],
        }];
        let mut stats = SymbolStats::default();
        let pdefs = infer_logical_parts(1, &[0], &raw);
        let parts = solve_score(&pdefs, &raw, 1, &mut stats);
        let score = Score {
            title: "Test".into(),
            divisions: 48,
            parts,
            pages_processed: 1,
            systems_detected: 1,
            staves_detected: 1,
            raw_measures_detected: 1,
            timings: Default::default(),
            symbol_stats: stats,
        };
        let xml = render_musicxml(&score);
        let metrics = crate::benchmark::analyze_musicxml_str(&xml, "faster-audiveris").unwrap();
        assert_eq!(metrics.parts, 1);
        assert_eq!(metrics.measures_per_part, 1);
        assert_eq!(metrics.valid_measures, 1);
        assert_eq!(metrics.invalid_measures, 0);
    }
}
