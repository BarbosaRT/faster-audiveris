use anyhow::Result;
use clap::Parser;
use faster_audiveris::benchmark::{analyze_musicxml_file, print_comparison, BenchmarkComparison};
use faster_audiveris::pipeline::{run_pipeline, PipelineConfig};
use std::fs;
use std::path::PathBuf;

#[derive(Parser, Debug)]
#[command(
    name = "faster-audiveris",
    version,
    about = "Blazing-fast parallel Rust OMR engine (PDF/image -> MusicXML 4.0)"
)]
struct Args {
    /// Input PDF or image (PNG/PGM/PBM) path
    #[arg(short, long)]
    input: PathBuf,

    /// Page range for PDF inputs (1-based, e.g. "17-18" or "1,3,5")
    #[arg(short, long)]
    pages: Option<String>,

    /// Output MusicXML path (.musicxml or .mxl)
    #[arg(short, long)]
    output: PathBuf,

    /// Optional extra compressed .mxl output path
    #[arg(long)]
    mxl_output: Option<PathBuf>,

    /// Target DPI when rasterizing non-1-bit PDFs with pdftoppm
    #[arg(long, default_value_t = 300)]
    dpi: u32,

    /// Keep full 600 DPI instead of downsampling 1-bit scans 2x to 300 DPI working grid
    #[arg(long)]
    keep_600dpi: bool,

    /// Skip automatic skew estimation & deskewing
    #[arg(long)]
    skip_deskew: bool,

    /// Compare output metrics against a baseline MusicXML/MXL file (e.g. Audiveris 5.11.0)
    #[arg(long)]
    benchmark_against: Option<PathBuf>,

    /// Baseline wall time in seconds (for speedup calculation)
    #[arg(long, default_value_t = 67.0)]
    baseline_seconds: f64,

    /// Optional path to write JSON benchmark report
    #[arg(long)]
    json_report: Option<PathBuf>,

    /// Verbose per-page diagnostics
    #[arg(short, long)]
    verbose: bool,
}

fn main() -> Result<()> {
    let args = Args::parse();
    let cfg = PipelineConfig {
        input: args.input,
        pages: args.pages,
        output: args.output.clone(),
        mxl_output: args.mxl_output.clone(),
        dpi: args.dpi,
        keep_600dpi: args.keep_600dpi,
        skip_deskew: args.skip_deskew,
        verbose: args.verbose,
    };

    let score = run_pipeline(&cfg)?;
    let t = &score.timings;
    let s = &score.symbol_stats;

    println!("faster-audiveris completed in {:.3} s ({:.3} s/page)", t.total_ms / 1000.0, (t.total_ms / 1000.0) / score.pages_processed.max(1) as f64);
    println!(
        "  Stages: extract={:.1}ms | preprocess={:.1}ms | staff={:.1}ms | segment={:.1}ms | recognize={:.1}ms | solve={:.1}ms | export={:.1}ms",
        t.extract_ms, t.preprocess_ms, t.staff_detect_ms, t.segment_ms, t.recognize_ms, t.solve_ms, t.export_ms
    );
    println!(
        "  Layout: {} pages, {} systems, {} staves, {} measures, {} parts ({})",
        score.pages_processed,
        score.systems_detected,
        score.staves_detected,
        score.raw_measures_detected,
        score.parts.len(),
        score
            .parts
            .iter()
            .map(|p| format!("{}:{}({}st)", p.id, p.name, p.staves))
            .collect::<Vec<_>>()
            .join(", ")
    );
    println!(
        "  Symbols: {} noteheads ({} chords), {} rests, {} clefs ({} inline), {} key changes, {} beams, {} accidentals, {} dots (raw {} / xml {}), {} trills (raw {} / xml {}), {} dynamics, {} wedges, {} slurs, {} articulations, {} repaired measures",
        s.noteheads,
        s.chords,
        s.rests,
        s.clefs_detected,
        s.inline_clefs,
        s.key_changes,
        s.beams,
        s.accidentals,
        s.emitted_dots,
        s.dots,
        s.emitted_dots,
        s.emitted_trills,
        s.trills,
        s.emitted_trills,
        s.dynamics,
        s.wedges,
        s.slurs,
        s.articulations,
        s.repaired_measures
    );

    if let Some(ref baseline_path) = args.benchmark_against {
        let ours = analyze_musicxml_file(&args.output, "faster-audiveris")?;
        let baseline = analyze_musicxml_file(baseline_path, "Audiveris 5.11.0")?;
        let baseline_ms = args.baseline_seconds * 1000.0;
        let cmp = BenchmarkComparison {
            ours,
            baseline,
            our_wall_ms: t.total_ms,
            baseline_wall_ms: baseline_ms,
            speedup_ratio: baseline_ms / t.total_ms.max(1e-3),
        };
        print_comparison(&cmp);
        if let Some(ref jp) = args.json_report {
            fs::write(jp, serde_json::to_string_pretty(&cmp)?)?;
        }
    } else if let Some(ref jp) = args.json_report {
        fs::write(jp, serde_json::to_string_pretty(&score)?)?;
    }

    Ok(())
}
