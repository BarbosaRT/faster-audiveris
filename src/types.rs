use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Exact positive/signed rational number (reduced) for musical durations & offsets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Rational {
    pub num: i64,
    pub den: i64,
}

impl Rational {
    pub const ZERO: Self = Self { num: 0, den: 1 };

    pub fn new(num: i64, den: i64) -> Self {
        assert!(den != 0, "Rational denominator cannot be zero");
        let (n, d) = if den < 0 { (-num, -den) } else { (num, den) };
        let g = gcd(n.unsigned_abs(), d.unsigned_abs()) as i64;
        Self {
            num: n / g,
            den: d / g,
        }
    }

    pub fn add(self, other: Self) -> Self {
        Self::new(self.num * other.den + other.num * self.den, self.den * other.den)
    }

    pub fn sub(self, other: Self) -> Self {
        Self::new(self.num * other.den - other.num * self.den, self.den * other.den)
    }

    pub fn mul(self, other: Self) -> Self {
        Self::new(self.num * other.num, self.den * other.den)
    }

    pub fn to_ticks(self, divisions: i32) -> i64 {
        // 1 whole note = 4 * divisions ticks
        let num = self.num * (divisions as i64) * 4;
        (num + self.den / 2) / self.den
    }

    pub fn to_f64(self) -> f64 {
        self.num as f64 / self.den as f64
    }
}

fn gcd(mut a: u64, mut b: u64) -> u64 {
    while b != 0 {
        let t = b;
        b = a % b;
        a = t;
    }
    a.max(1)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ClefKind {
    Treble, // G2
    Bass,   // F4
    Alto,   // C3
    Tenor,  // C4
}

impl ClefKind {
    pub fn sign_line(self) -> (&'static str, u8) {
        match self {
            ClefKind::Treble => ("G", 2),
            ClefKind::Bass => ("F", 4),
            ClefKind::Alto => ("C", 3),
            ClefKind::Tenor => ("C", 4),
        }
    }

    /// Diatonic step index (C0=0, D0=1, ..., B0=6, C1=7, ...) of the bottom staff line (line 1).
    pub fn bottom_line_diatonic(self) -> i32 {
        match self {
            ClefKind::Treble => 4 * 7 + 2, // E4
            ClefKind::Bass => 2 * 7 + 4,   // G2
            ClefKind::Alto => 3 * 7 + 3,   // F3
            ClefKind::Tenor => 3 * 7 + 1,  // D3
        }
    }

    /// Converts a staff step (0 = bottom line E4 in treble, +1 = space above, 8 = top line)
    /// into a diatonic pitch index (C0=0).
    pub fn staff_step_to_diatonic(self, step: i32) -> i32 {
        self.bottom_line_diatonic() + step
    }

    pub fn default_name(self) -> &'static str {
        match self {
            ClefKind::Treble => "Treble",
            ClefKind::Bass => "Bass",
            ClefKind::Alto => "Alto",
            ClefKind::Tenor => "Tenor",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClefChange {
    /// Horizontal position in pixels relative to the page.
    pub x: i32,
    pub clef: ClefKind,
    pub is_cue: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeySignature {
    /// -7..=+7 (flats negative, sharps positive)
    pub fifths: i8,
    pub canceled_naturals: u8,
}

impl KeySignature {
    /// Default key alter (-1, 0, +1) for diatonic step class 0..7 (C=0,D=1,E=2,F=3,G=4,A=5,B=6).
    pub fn alter_for_step(self, step_class: usize) -> i8 {
        const SHARP_ORDER: [usize; 7] = [3, 0, 4, 1, 5, 2, 6]; // F C G D A E B
        const FLAT_ORDER: [usize; 7] = [6, 2, 5, 1, 4, 0, 3]; // B E A D G C F
        if self.fifths > 0 {
            let n = (self.fifths as usize).min(7);
            if SHARP_ORDER[..n].contains(&step_class) {
                1
            } else {
                0
            }
        } else if self.fifths < 0 {
            let n = ((-self.fifths) as usize).min(7);
            if FLAT_ORDER[..n].contains(&step_class) {
                -1
            } else {
                0
            }
        } else {
            0
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimeSignature {
    pub beats: u8,
    pub beat_type: u8,
}

impl TimeSignature {
    pub fn measure_duration(self) -> Rational {
        Rational::new(self.beats as i64, self.beat_type as i64)
    }

    pub fn measure_ticks(self, divisions: i32) -> i64 {
        self.measure_duration().to_ticks(divisions)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Accidental {
    Sharp,
    Flat,
    Natural,
}

impl Accidental {
    pub fn alter(self) -> i8 {
        match self {
            Accidental::Sharp => 1,
            Accidental::Flat => -1,
            Accidental::Natural => 0,
        }
    }

    pub fn xml_name(self) -> &'static str {
        match self {
            Accidental::Sharp => "sharp",
            Accidental::Flat => "flat",
            Accidental::Natural => "natural",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum NoteType {
    Whole,
    Half,
    Quarter,
    Eighth,
    Sixteenth,
    ThirtySecond,
    SixtyFourth,
}

impl NoteType {
    pub fn base_duration(self) -> Rational {
        match self {
            NoteType::Whole => Rational::new(1, 1),
            NoteType::Half => Rational::new(1, 2),
            NoteType::Quarter => Rational::new(1, 4),
            NoteType::Eighth => Rational::new(1, 8),
            NoteType::Sixteenth => Rational::new(1, 16),
            NoteType::ThirtySecond => Rational::new(1, 32),
            NoteType::SixtyFourth => Rational::new(1, 64),
        }
    }

    pub fn from_beams(beams: u8) -> Self {
        match beams {
            0 => NoteType::Quarter,
            1 => NoteType::Eighth,
            2 => NoteType::Sixteenth,
            3 => NoteType::ThirtySecond,
            _ => NoteType::SixtyFourth,
        }
    }

    pub fn from_ticks(ticks: i64, divisions: i32) -> (Self, u8) {
        let q = divisions as i64;
        // Exact matches first (single or dotted)
        let table: &[(i64, NoteType, u8)] = &[
            (q * 4, NoteType::Whole, 0),
            (q * 3, NoteType::Half, 1),
            (q * 2, NoteType::Half, 0),
            (q * 3 / 2, NoteType::Quarter, 1),
            (q, NoteType::Quarter, 0),
            (q * 3 / 4, NoteType::Eighth, 1),
            (q / 2, NoteType::Eighth, 0),
            (q * 3 / 8, NoteType::Sixteenth, 1),
            (q / 4, NoteType::Sixteenth, 0),
            (q * 3 / 16, NoteType::ThirtySecond, 1),
            (q / 8, NoteType::ThirtySecond, 0),
            (q / 16, NoteType::SixtyFourth, 0),
        ];
        for &(t, nt, dots) in table {
            if t > 0 && t == ticks {
                return (nt, dots);
            }
        }
        // Fallback nearest non-dotted
        if ticks >= q * 3 {
            (NoteType::Whole, 0)
        } else if ticks >= q * 3 / 2 {
            (NoteType::Half, 0)
        } else if ticks >= q * 3 / 4 {
            (NoteType::Quarter, 0)
        } else if ticks >= q * 3 / 8 {
            (NoteType::Eighth, 0)
        } else if ticks >= q * 3 / 16 {
            (NoteType::Sixteenth, 0)
        } else if ticks >= q * 3 / 32 {
            (NoteType::ThirtySecond, 0)
        } else {
            (NoteType::SixtyFourth, 0)
        }
    }

    pub fn xml_name(self) -> &'static str {
        match self {
            NoteType::Whole => "whole",
            NoteType::Half => "half",
            NoteType::Quarter => "quarter",
            NoteType::Eighth => "eighth",
            NoteType::Sixteenth => "16th",
            NoteType::ThirtySecond => "32nd",
            NoteType::SixtyFourth => "64th",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pitch {
    pub step: char, // 'C'..'B'
    pub alter: i8,  // -1, 0, +1
    pub octave: i8, // 0..9
}

impl Pitch {
    pub fn from_diatonic(diatonic: i32, alter: i8) -> Self {
        const STEPS: [char; 7] = ['C', 'D', 'E', 'F', 'G', 'A', 'B'];
        let octave = diatonic.div_euclid(7) as i8;
        let idx = diatonic.rem_euclid(7) as usize;
        Self {
            step: STEPS[idx],
            alter,
            octave,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum StemDir {
    Up,
    Down,
    None,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RawNotehead {
    pub x: f32,
    pub y: f32,
    /// Half-steps relative to bottom staff line (0 = line 1, 8 = line 5, negative = below, >8 = above).
    pub staff_step: i32,
    pub hollow: bool,
    pub whole_like: bool,
    pub dots: u8,
    pub accidental: Option<Accidental>,
    pub stem_dir: StemDir,
    pub stem_x: Option<f32>,
    pub beam_count: u8,
    #[serde(default)]
    pub beam_left: u8,
    #[serde(default)]
    pub beam_right: u8,
    pub flag_count: u8,
    pub has_staccato: bool,
    pub has_accent: bool,
    pub confidence: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RawRest {
    pub x: f32,
    pub y: f32,
    pub note_type: NoteType,
    pub dots: u8,
    pub is_whole_measure_candidate: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DynamicKind {
    P,
    Pp,
    Mp,
    Mf,
    F,
    Ff,
    Fp,
    Sf,
}

impl DynamicKind {
    pub fn xml_tag(self) -> &'static str {
        match self {
            DynamicKind::P => "p",
            DynamicKind::Pp => "pp",
            DynamicKind::Mp => "mp",
            DynamicKind::Mf => "mf",
            DynamicKind::F => "f",
            DynamicKind::Ff => "ff",
            DynamicKind::Fp => "fp",
            DynamicKind::Sf => "sf",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum WedgeKind {
    Crescendo,
    Diminuendo,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RawMarking {
    pub x: f32,
    pub y: f32,
    pub end_x: f32,
    pub kind: MarkingKind,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum MarkingKind {
    Trill,
    Dynamic(DynamicKind),
    Wedge(WedgeKind),
    Slur,
    Tie,
    TupletThree,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BarlineKind {
    Regular,
    Double,
    Final,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RawMeasureContent {
    pub page_index: usize,
    pub system_index: usize,
    pub staff_in_system: usize,
    pub measure_in_system: usize,
    pub global_measure: usize,
    pub x0: i32,
    pub x1: i32,
    pub barline_after: BarlineKind,
    pub clefs: Vec<ClefChange>,
    pub key_sig: Option<KeySignature>,
    pub time_sig: Option<TimeSignature>,
    pub noteheads: Vec<RawNotehead>,
    pub rests: Vec<RawRest>,
    pub markings: Vec<RawMarking>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SolvedNote {
    pub pitch: Option<Pitch>, // None = rest
    pub duration_ticks: i64,
    pub note_type: NoteType,
    pub dots: u8,
    pub is_chord_member: bool,
    pub is_whole_measure_rest: bool,
    pub staff: u8, // 1-based within part
    pub voice: u8, // 1-based within part
    pub stem_dir: StemDir,
    pub accidental: Option<Accidental>,
    pub beam_begin: bool,
    pub beam_continue: bool,
    pub beam_end: bool,
    pub beam_level: u8,
    #[serde(default)]
    pub beam_states: Vec<BeamState>,
    pub tie_start: bool,
    pub tie_stop: bool,
    pub slur_start: bool,
    pub slur_stop: bool,
    pub trill: bool,
    pub staccato: bool,
    pub accent: bool,
    pub tuplet_actual: Option<u8>,
    pub tuplet_normal: Option<u8>,
    #[serde(default)]
    pub tuplet_start: bool,
    #[serde(default)]
    pub tuplet_stop: bool,
    #[serde(default)]
    pub clef_before: Option<ClefKind>,
    pub x: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BeamState {
    Begin,
    Continue,
    End,
    ForwardHook,
    BackwardHook,
}

impl BeamState {
    pub fn xml_name(self) -> &'static str {
        match self {
            BeamState::Begin => "begin",
            BeamState::Continue => "continue",
            BeamState::End => "end",
            BeamState::ForwardHook => "forward hook",
            BeamState::BackwardHook => "backward hook",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SolvedVoice {
    pub staff: u8,
    pub voice: u8,
    pub notes: Vec<SolvedNote>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SolvedMeasure {
    pub number: usize,
    pub divisions: Option<i32>,
    pub key_fifths: Option<i8>,
    pub time_sig: Option<TimeSignature>,
    pub clefs: Vec<(u8, ClefKind, bool)>, // (staff 1-based, clef, inline_after_start)
    pub barline_after: BarlineKind,
    pub voices: Vec<SolvedVoice>,
    pub dynamics: Vec<(u8, DynamicKind)>, // (staff, kind)
    pub wedges: Vec<(u8, WedgeKind)>,
    pub trills_count: usize,
    pub slurs_count: usize,
    pub expected_ticks: i64,
    pub was_repaired: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Part {
    pub id: String,
    pub name: String,
    pub abbreviation: String,
    pub staves: u8,
    pub measures: Vec<SolvedMeasure>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Score {
    pub title: String,
    pub divisions: i32,
    pub parts: Vec<Part>,
    pub pages_processed: usize,
    pub systems_detected: usize,
    pub staves_detected: usize,
    pub raw_measures_detected: usize,
    pub timings: StageTimings,
    pub symbol_stats: SymbolStats,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct StageTimings {
    pub extract_ms: f64,
    pub preprocess_ms: f64,
    pub staff_detect_ms: f64,
    pub segment_ms: f64,
    pub recognize_ms: f64,
    pub solve_ms: f64,
    pub export_ms: f64,
    pub total_ms: f64,
    pub per_page_ms: Vec<f64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SymbolStats {
    pub noteheads: usize,
    pub chords: usize,
    pub rests: usize,
    pub clefs_detected: usize,
    pub inline_clefs: usize,
    pub key_changes: usize,
    pub beams: usize,
    pub accidentals: usize,
    pub dots: usize,
    pub emitted_dots: usize,
    pub trills: usize,
    pub emitted_trills: usize,
    pub dynamics: usize,
    pub wedges: usize,
    pub slurs: usize,
    pub articulations: usize,
    pub tuplets: usize,
    pub repaired_measures: usize,
    pub raw_barlines: usize,
    pub counts_by_tag: BTreeMap<String, usize>,
}
