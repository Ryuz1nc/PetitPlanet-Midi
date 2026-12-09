//! 8-note Xingbu Gudi (星布谷地) music floor tile conversion & editing engine in Rust.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::midi_engine::{MidiNote, MidiSong};

pub const WALK_SECONDS_PER_20: f64 = 3.85;
pub const RUN_SECONDS_PER_20: f64 = 2.70;
pub const WALK_TILES_PER_SEC: f64 = 20.0 / WALK_SECONDS_PER_20; // ~5.1948
pub const RUN_TILES_PER_SEC: f64 = 20.0 / RUN_SECONDS_PER_20;   // ~7.4074

pub const VALID_TPB_FULL: &[f64] = &[1.0, 2.0, 3.0, 4.0, 6.0, 8.0];
pub const VALID_TPB_HALF: &[f64] = &[1.0, 1.5, 2.0, 2.5, 3.0, 3.5, 4.0, 5.0, 6.0, 8.0];

pub const TARGET_PITCHES: [u8; 8] = [60, 62, 64, 65, 67, 69, 71, 72];
#[allow(dead_code)]
const NOTE_NAMES_12: [&str; 12] = [
    "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
];

#[derive(Debug, Clone, Copy, Serialize)]
pub struct TileSpec {
    pub index: usize,
    pub midi_pitch: u8,
    pub cn_name: &'static str,
    pub cn_short: &'static str,
    pub solfege: &'static str,
    pub jianpu: &'static str,
    pub note_name: &'static str,
    pub color_hex: &'static str,
    pub border_hex: &'static str,
    pub text_hex: &'static str,
}

pub const TILE_SPECS: [TileSpec; 8] = [
    // Exact in-game 《星布谷地》 music floor tile palette (do -> re -> mi -> fa -> so -> la -> ti -> do')
    TileSpec { index: 0, midi_pitch: 60, cn_name: "哆", cn_short: "哆", solfege: "Do", jianpu: "1", note_name: "C4", color_hex: "#D589B8", border_hex: "#A85E8C", text_hex: "#FFFFFF" },
    TileSpec { index: 1, midi_pitch: 62, cn_name: "唻", cn_short: "唻", solfege: "Re", jianpu: "2", note_name: "D4", color_hex: "#9586C9", border_hex: "#6B5CA3", text_hex: "#FFFFFF" },
    TileSpec { index: 2, midi_pitch: 64, cn_name: "咪", cn_short: "咪", solfege: "Mi", jianpu: "3", note_name: "E4", color_hex: "#78B2DF", border_hex: "#4C86B8", text_hex: "#FFFFFF" },
    TileSpec { index: 3, midi_pitch: 65, cn_name: "发", cn_short: "发", solfege: "Fa", jianpu: "4", note_name: "F4", color_hex: "#74B88A", border_hex: "#4B8F62", text_hex: "#FFFFFF" },
    TileSpec { index: 4, midi_pitch: 67, cn_name: "嗦", cn_short: "嗦", solfege: "Sol", jianpu: "5", note_name: "G4", color_hex: "#C7CE6B", border_hex: "#98A03F", text_hex: "#32380B" },
    TileSpec { index: 5, midi_pitch: 69, cn_name: "啦", cn_short: "啦", solfege: "La", jianpu: "6", note_name: "A4", color_hex: "#DFD7A6", border_hex: "#B1A66E", text_hex: "#3E3818" },
    TileSpec { index: 6, midi_pitch: 71, cn_name: "西", cn_short: "西", solfege: "Ti", jianpu: "7", note_name: "B4", color_hex: "#F5CE62", border_hex: "#CA9E2D", text_hex: "#453204" },
    TileSpec { index: 7, midi_pitch: 72, cn_name: "高音哆", cn_short: "哆↑", solfege: "Do'", jianpu: "1̇", note_name: "C5", color_hex: "#E58B8B", border_hex: "#BD5E5E", text_hex: "#FFFFFF" },
];

pub fn target_pitch_to_index(pitch: i32) -> Option<usize> {
    match pitch {
        60 => Some(0),
        62 => Some(1),
        64 => Some(2),
        65 => Some(3),
        67 => Some(4),
        69 => Some(5),
        71 => Some(6),
        72 => Some(7),
        _ => None,
    }
}

pub fn black_key_neighbors(pitch: i32) -> Option<(usize, usize)> {
    match pitch {
        61 => Some((0, 1)),
        63 => Some((1, 2)),
        66 => Some((3, 4)),
        68 => Some((4, 5)),
        70 => Some((5, 6)),
        _ => None,
    }
}

fn is_white_pc(pitch: i32) -> bool {
    matches!(pitch.rem_euclid(12), 0 | 2 | 4 | 5 | 7 | 9 | 11)
}

#[allow(dead_code)]
pub fn midi_pitch_to_name(pitch: i32) -> String {
    let oct = pitch.div_euclid(12) - 1;
    let idx = pitch.rem_euclid(12) as usize;
    format!("{}{}", NOTE_NAMES_12[idx], oct)
}

pub fn format_grid_num(val: f64) -> String {
    if (val - val.round()).abs() < 1e-6 {
        format!("{}", val.round() as i64)
    } else {
        format!("{:.1}", val)
    }
}

pub fn get_speed_tps(speed_mode: &str) -> f64 {
    if speed_mode == "run" {
        RUN_TILES_PER_SEC
    } else {
        WALK_TILES_PER_SEC
    }
}

pub fn recommend_tiles_per_beat(orig_bpm: f64, speed_mode: &str, allow_half_grid: bool) -> f64 {
    let bpm = orig_bpm.max(20.0);
    let tps = get_speed_tps(speed_mode);
    let cands = if allow_half_grid {
        VALID_TPB_HALF
    } else {
        VALID_TPB_FULL
    };

    let mut best = cands[0];
    let mut best_key = (f64::INFINITY, 99u8);
    for &tpb in cands {
        let eff_bpm = (tps / tpb) * 60.0;
        let log_err = ((eff_bpm / bpm).log2().abs() * 1000.0).round() / 1000.0;
        let is_int = (tpb - tpb.round()).abs() < 1e-6;
        let sub_pen = if is_int && (tpb == 2.0 || tpb == 3.0 || tpb == 4.0) {
            0
        } else if tpb == 1.5 || tpb == 2.5 || tpb == 3.5 {
            1
        } else {
            2
        };
        if log_err < best_key.0 || ((log_err - best_key.0).abs() < 1e-9 && sub_pen < best_key.1) {
            best_key = (log_err, sub_pen);
            best = tpb;
        }
    }
    best
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConversionConfig {
    pub track_index: Option<usize>,
    pub clip_start_sec: f64,
    pub clip_end_sec: Option<f64>,
    pub trim_leading_silence: bool,
    #[serde(default)]
    pub pitch_min: Option<u8>,
    #[serde(default)]
    pub pitch_max: Option<u8>,

    pub speed_mode: String,        // "walk" | "run"
    pub allow_half_grid: bool,     // true -> 0.5, false -> 1.0
    pub auto_tiles_per_beat: bool,
    pub tiles_per_beat: f64,

    pub layout_mode: String,       // "single" | "dual"
    pub dual_black_key_sim: bool,
    pub dual_harmony_policy: String, // "second_highest" | "lowest"

    pub auto_transpose: bool,
    pub manual_transpose: i32,

    pub chord_policy: String,      // "loudest" | "smart_melody" | "highest" | "lowest"
    pub min_melody_velocity: u8,
    pub filter_accompaniment: bool,
    #[serde(default)]
    pub filter_leap_accompaniment: bool,
    pub octave_policy: String,     // "fold" | "clamp" | "skip"
    pub accidental_policy: String, // "snap" | "skip"
    pub collision_policy: String,  // "keep_highest" | "push_right"
}

impl Default for ConversionConfig {
    fn default() -> Self {
        Self {
            track_index: None,
            clip_start_sec: 0.0,
            clip_end_sec: None,
            trim_leading_silence: true,
            pitch_min: None,
            pitch_max: None,
            speed_mode: "walk".into(),
            allow_half_grid: true,
            auto_tiles_per_beat: true,
            tiles_per_beat: 2.5,
            layout_mode: "single".into(),
            dual_black_key_sim: true,
            dual_harmony_policy: "second_highest".into(),
            auto_transpose: true,
            manual_transpose: 0,
            chord_policy: "smart_melody".into(),
            min_melody_velocity: 0,
            filter_accompaniment: true,
            filter_leap_accompaniment: false,
            octave_policy: "fold".into(),
            accidental_policy: "snap".into(),
            collision_policy: "keep_highest".into(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlacedTile {
    pub cell_index: usize,
    pub tile_index: usize,
    pub lane: String, // "primary" | "secondary"
    pub source_pitch: u8,
    pub transposed_pitch: i32,
    pub source_start_sec: f64,
    pub sim_time_sec: f64,
    pub pos_tiles: f64,
    pub was_folded: bool,
    pub was_clamped: bool,
    pub was_snapped: bool,
    pub was_pushed: bool,
    pub is_black_key_sim: bool,
    pub is_harmony: bool,
    pub is_manual_edit: bool,
}

impl PlacedTile {
    pub fn status_note(&self) -> String {
        let mut tags = Vec::new();
        if self.is_manual_edit {
            tags.push("手动微调");
        }
        if self.is_black_key_sim {
            tags.push("黑键双砖模拟");
        }
        if self.is_harmony {
            tags.push("双音和声");
        }
        if self.was_folded {
            tags.push("八度折叠");
        }
        if self.was_clamped {
            tags.push("音域截断");
        }
        if self.was_snapped {
            tags.push("半音吸附");
        }
        if self.was_pushed {
            tags.push("碰撞顺延");
        }
        if tags.is_empty() {
            "精准命中".into()
        } else {
            tags.join(" / ")
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GridStep {
    pub cell_index: usize,
    pub primary: Option<PlacedTile>,
    pub secondary: Option<PlacedTile>,
}

impl GridStep {
    pub fn is_empty(&self) -> bool {
        self.primary.is_none() && self.secondary.is_none()
    }
    pub fn is_dyad(&self) -> bool {
        self.primary.is_some() && self.secondary.is_some()
    }
    pub fn is_black_key_dyad(&self) -> bool {
        match (&self.primary, &self.secondary) {
            (Some(p), Some(s)) => p.is_black_key_sim && s.is_black_key_sim,
            _ => false,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ConversionStats {
    pub input_melody_notes: usize,
    pub placed_primary_tiles: usize,
    pub placed_secondary_tiles: usize,
    pub placed_tiles: usize,
    pub dyad_steps: usize,
    pub black_key_sim_steps: usize,
    pub harmony_dyad_steps: usize,
    pub total_cells: usize,
    pub total_length_tiles: f64,
    pub exact_hits: usize,
    pub exact_ratio: f64,
    pub folded_count: usize,
    pub clamped_count: usize,
    pub snapped_count: usize,
    pub skipped_count: usize,
    pub collision_count: usize,
    pub filtered_accomp_count: usize,
    pub filtered_low_vel_count: usize,
    pub filtered_pitch_band_count: usize,
    pub filtered_leap_count: usize,
    pub tile_counts: [usize; 8],
    pub vel_min: u8,
    pub vel_max: u8,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConversionResult {
    pub layout_mode: String,
    pub speed_mode: String,
    pub grid_unit: f64,
    pub steps: Vec<GridStep>,
    pub effective_transpose: i32,
    pub suggested_transpose: i32,
    pub effective_tiles_per_sec: f64,
    pub effective_tiles_per_beat: f64,
    pub suggested_tiles_per_beat: f64,
    pub original_bpm: f64,
    pub effective_bpm: f64,
    pub tempo_ratio: f64,
    pub estimated_duration_sec: f64,
    pub clip_origin_sec: f64,
    pub clip_end_sec: f64,
    pub stats: ConversionStats,
    #[serde(skip)]
    pub clip_notes: Vec<MidiNote>,
}

impl ConversionResult {
    pub fn slots_per_tile(&self) -> usize {
        if self.grid_unit < 0.75 { 2 } else { 1 }
    }
}

pub fn group_chords(notes: &[MidiNote], window_sec: f64) -> Vec<Vec<MidiNote>> {
    if notes.is_empty() {
        return Vec::new();
    }
    let mut sorted = notes.to_vec();
    sorted.sort_by(|a, b| {
        a.start_sec
            .partial_cmp(&b.start_sec)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(b.pitch.cmp(&a.pitch))
    });

    let mut groups: Vec<Vec<MidiNote>> = Vec::new();
    let mut cur = vec![sorted[0].clone()];
    let mut grp_start = sorted[0].start_sec;

    for n in sorted.into_iter().skip(1) {
        if n.start_sec - grp_start <= window_sec {
            cur.push(n);
        } else {
            groups.push(cur);
            grp_start = n.start_sec;
            cur = vec![n];
        }
    }
    groups.push(cur);
    groups
}

pub fn suggest_velocity_threshold(notes: &[MidiNote]) -> u8 {
    if notes.len() < 4 {
        return 0;
    }
    let mut vels: Vec<u8> = notes.iter().map(|n| n.velocity).collect();
    vels.sort_unstable();
    let v_min = vels[0];
    let v_max = *vels.last().unwrap_or(&v_min);
    if v_max.saturating_sub(v_min) < 12 {
        return 0;
    }

    let total = vels.len() as f64;
    let mut best_t = 0u8;
    let mut best_var = -1.0f64;

    for t in (v_min + 2)..(v_max.saturating_sub(1)) {
        let mut low_sum = 0.0;
        let mut low_cnt = 0usize;
        let mut high_sum = 0.0;
        let mut high_cnt = 0usize;
        for &v in &vels {
            if v < t {
                low_sum += v as f64;
                low_cnt += 1;
            } else {
                high_sum += v as f64;
                high_cnt += 1;
            }
        }
        if low_cnt == 0 || high_cnt == 0 {
            continue;
        }
        let w0 = low_cnt as f64 / total;
        let w1 = high_cnt as f64 / total;
        let m0 = low_sum / low_cnt as f64;
        let m1 = high_sum / high_cnt as f64;
        let var = w0 * w1 * (m1 - m0) * (m1 - m0);
        if var > best_var {
            best_var = var;
            best_t = t;
        }
    }
    best_t.min(120)
}

pub fn pick_primary_note(group: &[MidiNote], policy: &str) -> MidiNote {
    match policy {
        "lowest" => group
            .iter()
            .min_by(|a, b| a.pitch.cmp(&b.pitch).then(b.velocity.cmp(&a.velocity)))
            .unwrap()
            .clone(),
        "highest" => group
            .iter()
            .max_by(|a, b| a.pitch.cmp(&b.pitch).then(a.velocity.cmp(&b.velocity)))
            .unwrap()
            .clone(),
        _ => group
            .iter()
            .max_by(|a, b| a.velocity.cmp(&b.velocity).then(a.pitch.cmp(&b.pitch)))
            .unwrap()
            .clone(),
    }
}

pub fn extract_smart_melody(
    chord_groups: &[Vec<MidiNote>],
    filter_accompaniment: bool,
) -> (Vec<(Vec<MidiNote>, MidiNote)>, usize) {
    if chord_groups.is_empty() {
        return (Vec::new(), 0);
    }

    let top_notes: Vec<&MidiNote> = chord_groups
        .iter()
        .map(|g| {
            g.iter()
                .max_by(|a, b| a.pitch.cmp(&b.pitch).then(a.velocity.cmp(&b.velocity)))
                .unwrap()
        })
        .collect();

    let mut top_pitches: Vec<u8> = top_notes.iter().map(|n| n.pitch).collect();
    top_pitches.sort_unstable();
    let melody_center = top_pitches[((top_pitches.len() - 1) as f64 * 0.70) as usize] as f64;

    let mut top_vels: Vec<u8> = top_notes.iter().map(|n| n.velocity).collect();
    top_vels.sort_unstable();
    let melody_vel_ref = top_vels[top_vels.len() / 2] as f64;

    let mut track_stats: HashMap<usize, Vec<u8>> = HashMap::new();
    for n in &top_notes {
        track_stats.entry(n.track_index).or_default().push(n.pitch);
    }
    let dominant_track = if track_stats.len() > 1 {
        track_stats
            .iter()
            .max_by(|a, b| {
                let sa = (a.1.iter().map(|&x| x as f64).sum::<f64>() / a.1.len() as f64)
                    + 0.08 * a.1.len().min(60) as f64;
                let sb = (b.1.iter().map(|&x| x as f64).sum::<f64>() / b.1.len() as f64)
                    + 0.08 * b.1.len().min(60) as f64;
                sa.partial_cmp(&sb).unwrap_or(std::cmp::Ordering::Equal)
            })
            .map(|(&ti, _)| ti)
    } else {
        None
    };

    let min_all_pitch = chord_groups
        .iter()
        .flat_map(|g| g.iter().map(|n| n.pitch))
        .min()
        .unwrap_or(60);
    let all_span = (*top_pitches.last().unwrap_or(&72) as i32) - (min_all_pitch as i32);

    let mut filtered_groups: Vec<Vec<MidiNote>> = Vec::new();
    let mut filtered_count = 0usize;
    let mut active_mel: Option<MidiNote> = None;

    for grp in chord_groups {
        if !filter_accompaniment {
            filtered_groups.push(grp.clone());
            continue;
        }
        let highest = grp
            .iter()
            .max_by(|a, b| a.pitch.cmp(&b.pitch).then(a.velocity.cmp(&b.velocity)))
            .unwrap();
        let loudest = grp
            .iter()
            .max_by(|a, b| a.velocity.cmp(&b.velocity).then(a.pitch.cmp(&b.pitch)))
            .unwrap();
        let onset_t = grp[0].start_sec;

        if all_span >= 18
            && (highest.pitch as f64) <= melody_center - 15.0
            && (loudest.velocity as f64) <= melody_vel_ref + 4.0
            && dominant_track.map_or(true, |dt| highest.track_index != dt)
        {
            filtered_count += 1;
            continue;
        }

        if let Some(ref prev) = active_mel {
            let still_ringing = prev.end_sec > onset_t + 0.045;
            let within_tail = (onset_t - prev.start_sec) <= 2.4;
            if still_ringing && within_tail {
                let diff_track_lower = highest.track_index != prev.track_index
                    && (highest.pitch as i32) <= (prev.pitch as i32) - 4
                    && (loudest.velocity as i32) <= (prev.velocity as i32) + 8;
                let far_below = (highest.pitch as i32) <= (prev.pitch as i32) - 7
                    && (highest.pitch as f64) <= melody_center - 5.0
                    && (loudest.velocity as i32) <= (prev.velocity as i32) + 10;
                let softer_below = (highest.pitch as i32) <= (prev.pitch as i32) - 3
                    && (loudest.velocity as i32) + 12 <= (prev.velocity as i32);
                if diff_track_lower || far_below || softer_below {
                    filtered_count += 1;
                    continue;
                }
            }
        }

        filtered_groups.push(grp.clone());
        let chosen_ref = if (loudest.velocity as i32) >= (highest.velocity as i32) + 16
            && (loudest.pitch as f64) >= melody_center - 10.0
        {
            loudest
        } else {
            highest
        };
        active_mel = Some(chosen_ref.clone());
    }

    if filtered_groups.is_empty() {
        filtered_groups = chord_groups.to_vec();
        filtered_count = 0;
    }

    let ordered: Vec<Vec<MidiNote>> = filtered_groups
        .into_iter()
        .map(|mut g| {
            g.sort_by(|a, b| b.pitch.cmp(&a.pitch).then(b.velocity.cmp(&a.velocity)));
            g
        })
        .collect();

    let node_score = |note: &MidiNote, grp: &[MidiNote], rank: usize| -> f64 {
        let mut sc = 0.0;
        if grp.len() > 1 {
            let max_v = grp.iter().map(|x| x.velocity).max().unwrap_or(0);
            let mean_v = grp.iter().map(|x| x.velocity as f64).sum::<f64>() / grp.len() as f64;
            let diff = (note.velocity as f64 - mean_v).clamp(-40.0, 40.0);
            sc += diff / 4.5;
            if note.velocity == max_v {
                sc += 2.6;
            }
        }
        sc += match rank {
            0 => 1.6,
            1 => 0.8,
            2 => 0.0,
            r => -0.7 * (r - 2) as f64,
        };
        let pf = note.pitch as f64;
        if pf < melody_center - 10.0 {
            sc -= 0.35 * ((melody_center - 10.0) - pf);
        } else if pf > melody_center + 15.0 {
            sc -= 0.20 * (pf - (melody_center + 15.0));
        }
        if dominant_track == Some(note.track_index) {
            sc += 0.9;
        }
        let dur = note.end_sec - note.start_sec;
        if dur < 0.07 {
            sc -= 0.6;
        } else if dur >= 0.18 {
            sc += 0.4;
        }
        sc
    };

    let trans_score = |prev: &MidiNote, curr: &MidiNote| -> f64 {
        let interval = (curr.pitch as i32 - prev.pitch as i32).abs();
        let mut sc = match interval {
            0..=2 => 3.2,
            3..=5 => 2.6,
            6..=7 => 1.6,
            8..=9 => 0.6,
            10..=12 => -0.6,
            d => -0.6 - 0.55 * (d - 12) as f64,
        };
        if curr.track_index == prev.track_index {
            sc += 1.4;
        }
        if (curr.velocity as i32 - prev.velocity as i32).abs() > 28 {
            sc -= 0.8;
        }
        sc
    };

    let n_g = ordered.len();
    let mut dp: Vec<Vec<f64>> = Vec::with_capacity(n_g);
    let mut bp: Vec<Vec<usize>> = Vec::with_capacity(n_g);

    dp.push(
        ordered[0]
            .iter()
            .enumerate()
            .map(|(r, n)| node_score(n, &ordered[0], r))
            .collect(),
    );
    bp.push(vec![0; ordered[0].len()]);

    for i in 1..n_g {
        let mut cur_sc = Vec::with_capacity(ordered[i].len());
        let mut cur_bp = Vec::with_capacity(ordered[i].len());
        for (r, cn) in ordered[i].iter().enumerate() {
            let nsc = node_score(cn, &ordered[i], r);
            let mut best_v = f64::NEG_INFINITY;
            let mut best_j = 0usize;
            for (j, pn) in ordered[i - 1].iter().enumerate() {
                let v = dp[i - 1][j] + trans_score(pn, cn) + nsc;
                if v > best_v {
                    best_v = v;
                    best_j = j;
                }
            }
            cur_sc.push(best_v);
            cur_bp.push(best_j);
        }
        dp.push(cur_sc);
        bp.push(cur_bp);
    }

    let mut chosen = vec![0usize; n_g];
    chosen[n_g - 1] = dp[n_g - 1]
        .iter()
        .enumerate()
        .max_by(|a, b| a.1.partial_cmp(b.1).unwrap_or(std::cmp::Ordering::Equal))
        .map(|(idx, _)| idx)
        .unwrap_or(0);
    for i in (0..n_g - 1).rev() {
        chosen[i] = bp[i + 1][chosen[i + 1]];
    }

    let pairs = ordered
        .into_iter()
        .enumerate()
        .map(|(i, grp)| {
            let mel = grp[chosen[i]].clone();
            (grp, mel)
        })
        .collect();

    (pairs, filtered_count)
}

pub fn find_best_transpose(notes: &[MidiNote]) -> i32 {
    if notes.is_empty() {
        return 0;
    }
    let mut pitches: Vec<i32> = notes.iter().map(|n| n.pitch as i32).collect();
    pitches.sort_unstable();
    let min_p = pitches[0];
    let max_p = *pitches.last().unwrap();
    let median_p = pitches[pitches.len() / 2] as f64;

    let low_shift = (60 - max_p).min(-24).max(-48);
    let high_shift = (72 - min_p).max(24).min(48);

    let mut best_shift = 0i32;
    let mut best_score = f64::NEG_INFINITY;

    for shift in low_shift..=high_shift {
        let mut sc = 0.0;
        for &p in &pitches {
            let tp = p + shift;
            if target_pitch_to_index(tp).is_some() {
                sc += 10.0;
            } else if is_white_pc(tp) {
                let oct_dist = if tp < 60 {
                    (60 - tp + 11) / 12
                } else {
                    (tp - 72 + 11) / 12
                };
                sc += (4.5 - 0.8 * oct_dist as f64).max(1.0);
            } else if (60..=72).contains(&tp) {
                sc -= 3.5;
            } else {
                sc -= 5.5;
            }
        }
        sc -= 0.05 * ((median_p + shift as f64) - 66.0).abs();
        sc -= 0.005 * shift.abs() as f64;
        if sc > best_score {
            best_score = sc;
            best_shift = shift;
        }
    }
    best_shift
}

fn normalize_octave(tp: i32, policy: &str) -> (Option<i32>, bool, bool) {
    if (60..=72).contains(&tp) {
        return (Some(tp), false, false);
    }
    match policy {
        "skip" => (None, false, false),
        "clamp" => (Some(if tp < 60 { 60 } else { 72 }), false, true),
        _ => {
            let mut p = tp;
            while p < 60 {
                p += 12;
            }
            while p > 72 {
                p -= 12;
            }
            (Some(p), true, false)
        }
    }
}

fn map_pitch_single(
    tp: i32,
    octave_policy: &str,
    accidental_policy: &str,
) -> (Option<usize>, bool, bool, bool) {
    let (p_opt, folded, clamped) = normalize_octave(tp, octave_policy);
    let p = match p_opt {
        Some(v) => v,
        None => return (None, false, false, false),
    };
    if let Some(idx) = target_pitch_to_index(p) {
        return (Some(idx), folded, clamped, false);
    }
    if accidental_policy == "skip" {
        return (None, folded, clamped, false);
    }
    let nearest = TARGET_PITCHES
        .iter()
        .copied()
        .min_by_key(|&t| ((t as i32 - p).abs(), t))
        .unwrap();
    (target_pitch_to_index(nearest as i32), folded, clamped, true)
}

pub fn rebuild_result_stats(result: &mut ConversionResult) {
    let unit = result.grid_unit;
    let tps = result.effective_tiles_per_sec.max(0.1);
    let spt = result.slots_per_tile();

    let last_non_empty = result.steps.iter().rposition(|s| !s.is_empty());
    let Some(last_idx) = last_non_empty else {
        result.steps.clear();
        let st = &mut result.stats;
        st.placed_primary_tiles = 0;
        st.placed_secondary_tiles = 0;
        st.placed_tiles = 0;
        st.dyad_steps = 0;
        st.black_key_sim_steps = 0;
        st.harmony_dyad_steps = 0;
        st.total_cells = 0;
        st.total_length_tiles = 0.0;
        st.exact_hits = 0;
        st.exact_ratio = 0.0;
        st.tile_counts = [0; 8];
        result.estimated_duration_sec = 0.0;
        return;
    };

    let needed = last_idx + spt;
    if result.steps.len() < needed {
        for i in result.steps.len()..needed {
            result.steps.push(GridStep {
                cell_index: i,
                primary: None,
                secondary: None,
            });
        }
    } else if result.steps.len() > needed {
        result.steps.truncate(needed);
    }

    let mut counts = [0usize; 8];
    let (mut p_cnt, mut s_cnt, mut dyad_cnt, mut bk_cnt, mut harm_cnt) = (0, 0, 0, 0, 0);
    let (mut exact_cnt, mut fold_cnt, mut clamp_cnt, mut snap_cnt) = (0, 0, 0, 0);

    for (idx, step) in result.steps.iter_mut().enumerate() {
        step.cell_index = idx;
        let pos = idx as f64 * unit;
        let sim_t = pos / tps;

        if let Some(ref mut t) = step.primary {
            t.cell_index = idx;
            t.pos_tiles = pos;
            t.sim_time_sec = sim_t;
            p_cnt += 1;
            counts[t.tile_index.min(7)] += 1;
            if !t.was_folded && !t.was_clamped && !t.was_snapped && !t.is_black_key_sim {
                exact_cnt += 1;
            }
            if t.was_folded {
                fold_cnt += 1;
            }
            if t.was_clamped {
                clamp_cnt += 1;
            }
            if t.was_snapped {
                snap_cnt += 1;
            }
        }
        if let Some(ref mut t2) = step.secondary {
            t2.cell_index = idx;
            t2.pos_tiles = pos;
            t2.sim_time_sec = sim_t;
            s_cnt += 1;
            counts[t2.tile_index.min(7)] += 1;
        }
        if step.is_dyad() {
            dyad_cnt += 1;
            if step.is_black_key_dyad() {
                bk_cnt += 1;
            } else {
                harm_cnt += 1;
            }
        }
    }

    let total_len = (last_idx as f64 * unit) + 1.0;
    let st = &mut result.stats;
    st.placed_primary_tiles = p_cnt;
    st.placed_secondary_tiles = s_cnt;
    st.placed_tiles = p_cnt + s_cnt;
    st.dyad_steps = dyad_cnt;
    st.black_key_sim_steps = bk_cnt;
    st.harmony_dyad_steps = harm_cnt;
    st.total_cells = result.steps.len();
    st.total_length_tiles = total_len;
    st.exact_hits = exact_cnt;
    st.exact_ratio = if st.input_melody_notes > 0 {
        exact_cnt as f64 / st.input_melody_notes as f64
    } else if p_cnt > 0 {
        exact_cnt as f64 / p_cnt as f64
    } else {
        0.0
    };
    st.folded_count = fold_cnt;
    st.clamped_count = clamp_cnt;
    st.snapped_count = snap_cnt;
    st.tile_counts = counts;
    result.estimated_duration_sec = total_len / tps;
}

/// Prune brief off-beat cross-octave accompaniment spikes (e.g., interleaved left-hand arpeggios
/// that jump >= 13 semitones away from the surrounding melody stream and immediately jump back).
fn filter_interleaved_leap_accompaniment(
    pairs: Vec<(Vec<MidiNote>, MidiNote)>,
) -> (Vec<(Vec<MidiNote>, MidiNote)>, usize) {
    let n = pairs.len();
    if n < 4 {
        return (pairs, 0);
    }

    // Compute local median pitch over a 7-note neighborhood (robust to 1-2 interleaved spikes!)
    let mut local_anchor = vec![0i32; n];
    for i in 0..n {
        let lo = i.saturating_sub(3);
        let hi = (i + 4).min(n);
        let mut win: Vec<i32> = pairs[lo..hi].iter().map(|(_, m)| m.pitch as i32).collect();
        win.sort_unstable();
        // Slight bias toward upper-median (index ~60%) since right-hand melody typically sits higher than LH arpeggios
        let pick_idx = ((win.len() * 3) / 5).min(win.len() - 1);
        local_anchor[i] = win[pick_idx];
    }

    let mut kept = Vec::with_capacity(n);
    let mut removed = 0usize;
    for (i, item) in pairs.into_iter().enumerate() {
        let p = item.1.pitch as i32;
        let anchor = local_anchor[i];
        let diff = (p - anchor).abs();
        let is_low_spike = (anchor - p) >= 13;
        let is_extreme_spike = diff >= 17;
        if is_low_spike || is_extreme_spike {
            removed += 1;
        } else {
            kept.push(item);
        }
    }
    (kept, removed)
}

/// Find the best 1-octave (12-semitone) pitch band `[lo, lo + 12]` inside the current time clip
/// that maximizes salient melody note coverage & diatonic concentration for nearly lossless 8-tile mapping.
pub fn suggest_one_octave_band(song: &MidiSong, config: &ConversionConfig) -> Option<(u8, u8)> {
    let clip_start = config.clip_start_sec.max(0.0);
    let clip_end = config
        .clip_end_sec
        .map(|e| e.min(song.duration_sec))
        .unwrap_or(song.duration_sec)
        .max(clip_start);
    let notes = song.get_notes(config.track_index, clip_start, Some(clip_end), true);
    if notes.is_empty() {
        return None;
    }

    let min_p = notes.iter().map(|n| n.pitch).min().unwrap_or(60);
    let max_p = notes.iter().map(|n| n.pitch).max().unwrap_or(72);
    if max_p.saturating_sub(min_p) <= 12 {
        return Some((min_p, max_p));
    }

    // Group onsets so a single thick chord doesn't outweigh a continuous melodic line
    let groups = group_chords(&notes, 0.035);
    let p_range = (max_p - min_p).max(1) as f64;
    let mut best_lo = min_p;
    let mut best_score = f64::NEG_INFINITY;

    for lo in min_p..=(max_p.saturating_sub(12)) {
        let hi = lo + 12;
        let mut score = 0.0f64;
        let mut covered_onsets = 0usize;
        let mut distinct_pitches = [false; 13];

        for g in &groups {
            // Best note inside this 1-octave window for this onset group
            if let Some(best_n) = g
                .iter()
                .filter(|n| n.pitch >= lo && n.pitch <= hi)
                .max_by(|a, b| a.velocity.cmp(&b.velocity).then(a.pitch.cmp(&b.pitch)))
            {
                covered_onsets += 1;
                distinct_pitches[(best_n.pitch - lo) as usize] = true;
                let rel_pitch = (best_n.pitch - min_p) as f64 / p_range;
                let vel_w = 0.65 + 0.55 * (best_n.velocity as f64 / 127.0);
                // Prefer upper singing register over low left-hand bass accompaniment
                let reg_w = 0.72 + 0.58 * rel_pitch;
                score += vel_w * reg_w;
            }
        }
        let diversity = distinct_pitches.iter().filter(|&&b| b).count() as f64;
        // Gentle reward for having genuine melodic movement (3..8 distinct pitches) rather than a 1-note bass pedal
        let div_bonus = (diversity.min(7.0) / 7.0) * (covered_onsets as f64) * 0.28;
        let total = score + div_bonus;
        if total > best_score {
            best_score = total;
            best_lo = lo;
        }
    }

    Some((best_lo, (best_lo + 12).min(127)))
}

pub fn convert_midi_to_tiles(song: &MidiSong, config: &ConversionConfig) -> ConversionResult {
    let clip_start = config.clip_start_sec.max(0.0);
    let clip_end = config
        .clip_end_sec
        .map(|e| e.min(song.duration_sec))
        .unwrap_or(song.duration_sec)
        .max(clip_start);

    let raw_clip_notes = song.get_notes(config.track_index, clip_start, Some(clip_end), true);
    let mut filtered_pitch_band_count = 0usize;
    let clip_notes: Vec<MidiNote> = if config.pitch_min.is_some() || config.pitch_max.is_some() {
        let p_lo = config.pitch_min.unwrap_or(0);
        let p_hi = config.pitch_max.unwrap_or(127).max(p_lo);
        raw_clip_notes
            .into_iter()
            .filter(|n| {
                let keep = n.pitch >= p_lo && n.pitch <= p_hi;
                if !keep {
                    filtered_pitch_band_count += 1;
                }
                keep
            })
            .collect()
    } else {
        raw_clip_notes
    };
    let vel_min = clip_notes.iter().map(|n| n.velocity).min().unwrap_or(0);
    let vel_max = clip_notes.iter().map(|n| n.velocity).max().unwrap_or(0);

    let grid_unit = if config.allow_half_grid { 0.5 } else { 1.0 };
    let spt = if config.allow_half_grid { 2usize } else { 1usize };

    let orig_bpm = song.primary_bpm.max(20.0);
    let eff_tps = get_speed_tps(&config.speed_mode);
    let suggested_tpb = recommend_tiles_per_beat(orig_bpm, &config.speed_mode, config.allow_half_grid);
    let mut eff_tpb = if config.auto_tiles_per_beat {
        suggested_tpb
    } else {
        config.tiles_per_beat.max(0.5)
    };
    if !config.allow_half_grid {
        eff_tpb = eff_tpb.round().max(1.0);
    }

    let effective_bpm = (eff_tps / eff_tpb) * 60.0;
    let tempo_ratio = effective_bpm / orig_bpm;

    let raw_groups = group_chords(&clip_notes, 0.028);
    let (mut selected_pairs, filtered_accomp_count) = if config.chord_policy == "smart_melody" {
        extract_smart_melody(&raw_groups, config.filter_accompaniment)
    } else {
        (
            raw_groups
                .into_iter()
                .map(|g| {
                    let m = pick_primary_note(&g, &config.chord_policy);
                    (g, m)
                })
                .collect(),
            0,
        )
    };

    let mut filtered_low_vel_count = 0usize;
    if config.min_melody_velocity > 0 {
        let min_v = config.min_melody_velocity;
        let mut kept = Vec::with_capacity(selected_pairs.len());
        for (g, m) in selected_pairs {
            if m.velocity >= min_v {
                kept.push((g, m));
            } else {
                filtered_low_vel_count += 1;
            }
        }
        selected_pairs = kept;
    }

    let mut filtered_leap_count = 0usize;
    if config.filter_leap_accompaniment {
        let (kept, dropped) = filter_interleaved_leap_accompaniment(selected_pairs);
        selected_pairs = kept;
        filtered_leap_count = dropped;
    }

    let melody: Vec<MidiNote> = selected_pairs.iter().map(|(_, m)| m.clone()).collect();
    let suggested_transpose = find_best_transpose(&melody);
    let eff_transpose = if config.auto_transpose {
        suggested_transpose
    } else {
        config.manual_transpose
    };

    let mut stats = ConversionStats {
        input_melody_notes: melody.len(),
        filtered_accomp_count,
        filtered_low_vel_count,
        filtered_pitch_band_count,
        filtered_leap_count,
        vel_min,
        vel_max,
        ..Default::default()
    };

    if selected_pairs.is_empty() {
        return ConversionResult {
            layout_mode: config.layout_mode.clone(),
            speed_mode: config.speed_mode.clone(),
            grid_unit,
            steps: Vec::new(),
            effective_transpose: eff_transpose,
            suggested_transpose,
            effective_tiles_per_sec: eff_tps,
            effective_tiles_per_beat: eff_tpb,
            suggested_tiles_per_beat: suggested_tpb,
            original_bpm: orig_bpm,
            effective_bpm,
            tempo_ratio,
            estimated_duration_sec: 0.0,
            clip_origin_sec: clip_start,
            clip_end_sec: clip_end,
            stats,
            clip_notes,
        };
    }

    let origin_sec = if config.trim_leading_silence {
        melody[0].start_sec
    } else {
        clip_start
    };
    let origin_beat = if config.trim_leading_silence {
        melody[0].start_beat
    } else {
        song.sec_to_beat(clip_start)
    };

    let mut step_map: HashMap<usize, GridStep> = HashMap::new();
    let find_overlap = |slot: usize, map: &HashMap<usize, GridStep>| -> Option<usize> {
        let start = slot.saturating_sub(spt - 1);
        let end = slot + spt;
        for cand in start..end {
            if let Some(st) = map.get(&cand) {
                if st.primary.is_some() {
                    return Some(cand);
                }
            }
        }
        None
    };

    for (grp, primary_note) in selected_pairs {
        let transposed_p = primary_note.pitch as i32 + eff_transpose;
        let (norm_opt, was_folded, was_clamped) = normalize_octave(transposed_p, &config.octave_policy);
        let Some(norm_p) = norm_opt else {
            stats.skipped_count += 1;
            continue;
        };

        let primary_tile_idx: usize;
        let mut secondary_sim_idx: Option<usize> = None;
        let mut was_snapped = false;
        let mut is_black_sim = false;

        if let Some(idx) = target_pitch_to_index(norm_p) {
            primary_tile_idx = idx;
        } else if config.layout_mode == "dual"
            && config.dual_black_key_sim
            && black_key_neighbors(norm_p).is_some()
        {
            let (low_i, high_i) = black_key_neighbors(norm_p).unwrap();
            primary_tile_idx = low_i;
            secondary_sim_idx = Some(high_i);
            is_black_sim = true;
        } else {
            if config.accidental_policy == "skip" {
                stats.skipped_count += 1;
                continue;
            }
            let nearest = TARGET_PITCHES
                .iter()
                .copied()
                .min_by_key(|&t| ((t as i32 - norm_p).abs(), t))
                .unwrap();
            primary_tile_idx = target_pitch_to_index(nearest as i32).unwrap();
            was_snapped = true;
        }

        let rel_beat = (primary_note.start_beat - origin_beat).max(0.0);
        let mut slot_idx = ((rel_beat * eff_tpb) / grid_unit).round().max(0.0) as usize;
        let mut was_pushed = false;

        if let Some(conflict) = find_overlap(slot_idx, &step_map) {
            stats.collision_count += 1;
            if config.collision_policy == "push_right" {
                let mut probe = conflict + spt;
                let limit = slot_idx + 6 * spt;
                while find_overlap(probe, &step_map).is_some() && probe < limit {
                    probe += 1;
                }
                if find_overlap(probe, &step_map).is_none() {
                    slot_idx = probe;
                    was_pushed = true;
                } else {
                    if let Some(existing) = step_map.get(&conflict).and_then(|s| s.primary.as_ref()) {
                        if primary_note.pitch <= existing.source_pitch {
                            continue;
                        }
                    }
                    step_map.remove(&conflict);
                    slot_idx = conflict;
                }
            } else {
                if let Some(existing) = step_map.get(&conflict).and_then(|s| s.primary.as_ref()) {
                    if primary_note.pitch <= existing.source_pitch {
                        continue;
                    }
                }
                step_map.remove(&conflict);
                slot_idx = conflict;
            }
        }

        let pos_tiles = slot_idx as f64 * grid_unit;
        let sim_t = pos_tiles / eff_tps;

        let placed_primary = PlacedTile {
            cell_index: slot_idx,
            tile_index: primary_tile_idx,
            lane: "primary".into(),
            source_pitch: primary_note.pitch,
            transposed_pitch: transposed_p,
            source_start_sec: primary_note.start_sec,
            sim_time_sec: sim_t,
            pos_tiles,
            was_folded,
            was_clamped,
            was_snapped,
            was_pushed,
            is_black_key_sim: is_black_sim,
            is_harmony: false,
            is_manual_edit: false,
        };

        let mut secondary_tile: Option<PlacedTile> = None;
        if config.layout_mode == "dual" {
            if let (true, Some(sec_i)) = (is_black_sim, secondary_sim_idx) {
                secondary_tile = Some(PlacedTile {
                    cell_index: slot_idx,
                    tile_index: sec_i,
                    lane: "secondary".into(),
                    source_pitch: primary_note.pitch,
                    transposed_pitch: transposed_p,
                    source_start_sec: primary_note.start_sec,
                    sim_time_sec: sim_t,
                    pos_tiles,
                    was_folded,
                    was_clamped,
                    was_snapped: false,
                    was_pushed,
                    is_black_key_sim: true,
                    is_harmony: false,
                    is_manual_edit: false,
                });
            } else if grp.len() > 1 {
                let mut others: Vec<&MidiNote> = grp
                    .iter()
                    .filter(|n| {
                        !(n.pitch == primary_note.pitch
                            && n.start_tick == primary_note.start_tick
                            && n.track_index == primary_note.track_index)
                    })
                    .collect();
                if config.dual_harmony_policy == "lowest" {
                    others.sort_by(|a, b| a.pitch.cmp(&b.pitch).then(b.velocity.cmp(&a.velocity)));
                } else {
                    others.sort_by(|a, b| b.pitch.cmp(&a.pitch).then(b.velocity.cmp(&a.velocity)));
                }
                for sec_note in others {
                    let sec_tp = sec_note.pitch as i32 + eff_transpose;
                    let (s_idx_opt, sf, sc, ss) =
                        map_pitch_single(sec_tp, &config.octave_policy, &config.accidental_policy);
                    if let Some(s_idx) = s_idx_opt {
                        if s_idx != primary_tile_idx {
                            secondary_tile = Some(PlacedTile {
                                cell_index: slot_idx,
                                tile_index: s_idx,
                                lane: "secondary".into(),
                                source_pitch: sec_note.pitch,
                                transposed_pitch: sec_tp,
                                source_start_sec: sec_note.start_sec,
                                sim_time_sec: sim_t,
                                pos_tiles,
                                was_folded: sf,
                                was_clamped: sc,
                                was_snapped: ss,
                                was_pushed,
                                is_black_key_sim: false,
                                is_harmony: true,
                                is_manual_edit: false,
                            });
                            break;
                        }
                    }
                }
            }
        }

        step_map.insert(
            slot_idx,
            GridStep {
                cell_index: slot_idx,
                primary: Some(placed_primary),
                secondary: secondary_tile,
            },
        );
    }

    let max_slot = step_map.keys().copied().max();
    let steps = match max_slot {
        Some(ms) => (0..(ms + spt))
            .map(|i| {
                step_map.remove(&i).unwrap_or(GridStep {
                    cell_index: i,
                    primary: None,
                    secondary: None,
                })
            })
            .collect(),
        None => Vec::new(),
    };

    let mut result = ConversionResult {
        layout_mode: config.layout_mode.clone(),
        speed_mode: config.speed_mode.clone(),
        grid_unit,
        steps,
        effective_transpose: eff_transpose,
        suggested_transpose,
        effective_tiles_per_sec: eff_tps,
        effective_tiles_per_beat: eff_tpb,
        suggested_tiles_per_beat: suggested_tpb,
        original_bpm: orig_bpm,
        effective_bpm,
        tempo_ratio,
        estimated_duration_sec: 0.0,
        clip_origin_sec: origin_sec,
        clip_end_sec: clip_end,
        stats,
        clip_notes,
    };
    rebuild_result_stats(&mut result);
    result
}

// ----------------------------------------------------------------------
// Manual Editing Operations
// ----------------------------------------------------------------------
fn ensure_capacity(result: &mut ConversionResult, slot_idx: usize) {
    let needed = slot_idx + result.slots_per_tile() + 1;
    while result.steps.len() < needed {
        let i = result.steps.len();
        result.steps.push(GridStep {
            cell_index: i,
            primary: None,
            secondary: None,
        });
    }
}

fn effective_lane(result: &ConversionResult, lane: &str) -> &'static str {
    if lane == "secondary" && result.layout_mode == "dual" {
        "secondary"
    } else {
        "primary"
    }
}

pub fn edit_set_tile(result: &mut ConversionResult, slot_idx: usize, lane: &str, tile_idx: usize) -> bool {
    let lane = effective_lane(result, lane);
    ensure_capacity(result, slot_idx);

    if result.slots_per_tile() == 2 {
        for nbr in [slot_idx.checked_sub(1), Some(slot_idx + 1)].into_iter().flatten() {
            if nbr < result.steps.len() {
                if lane == "secondary" {
                    result.steps[nbr].secondary = None;
                } else {
                    result.steps[nbr].primary = None;
                }
            }
        }
    }

    let spec = TILE_SPECS[tile_idx.min(7)];
    let pos = slot_idx as f64 * result.grid_unit;
    let sim_t = pos / result.effective_tiles_per_sec.max(0.1);
    let existing = if lane == "secondary" {
        result.steps[slot_idx].secondary.as_ref()
    } else {
        result.steps[slot_idx].primary.as_ref()
    };

    let tile = PlacedTile {
        cell_index: slot_idx,
        tile_index: spec.index,
        lane: lane.into(),
        source_pitch: existing.map(|e| e.source_pitch).unwrap_or(spec.midi_pitch),
        transposed_pitch: spec.midi_pitch as i32,
        source_start_sec: existing.map(|e| e.source_start_sec).unwrap_or(sim_t),
        sim_time_sec: sim_t,
        pos_tiles: pos,
        was_folded: false,
        was_clamped: false,
        was_snapped: false,
        was_pushed: false,
        is_black_key_sim: false,
        is_harmony: false,
        is_manual_edit: true,
    };

    if lane == "secondary" {
        result.steps[slot_idx].secondary = Some(tile);
    } else {
        result.steps[slot_idx].primary = Some(tile);
    }
    rebuild_result_stats(result);
    true
}

pub fn edit_delete_tile(result: &mut ConversionResult, slot_idx: usize, lane: &str) -> bool {
    if slot_idx >= result.steps.len() {
        return false;
    }
    let lane = effective_lane(result, lane);
    let changed = if lane == "secondary" {
        result.steps[slot_idx].secondary.take().is_some()
    } else {
        result.steps[slot_idx].primary.take().is_some()
    };
    if changed {
        rebuild_result_stats(result);
    }
    changed
}

pub fn edit_transpose_tile(
    result: &mut ConversionResult,
    slot_idx: usize,
    lane: &str,
    delta: i32,
) -> Option<usize> {
    if slot_idx >= result.steps.len() {
        return None;
    }
    let lane = effective_lane(result, lane);
    let cur_idx = if lane == "secondary" {
        result.steps[slot_idx].secondary.as_ref()?.tile_index
    } else {
        result.steps[slot_idx].primary.as_ref()?.tile_index
    };
    let next = (cur_idx as i32 + delta).clamp(0, 7) as usize;
    if next != cur_idx {
        edit_set_tile(result, slot_idx, lane, next);
    }
    Some(next)
}

pub fn edit_nudge_tile(
    result: &mut ConversionResult,
    slot_idx: usize,
    lane: &str,
    delta_slots: i32,
) -> Option<usize> {
    if slot_idx >= result.steps.len() || delta_slots == 0 {
        return None;
    }
    let target_i = slot_idx as i32 + delta_slots;
    if target_i < 0 {
        return None;
    }
    let target = target_i as usize;
    let lane = effective_lane(result, lane);

    let exists = if lane == "secondary" {
        result.steps[slot_idx].secondary.is_some()
    } else {
        result.steps[slot_idx].primary.is_some()
    };
    if !exists {
        return None;
    }

    ensure_capacity(result, target);
    let spt = result.slots_per_tile();
    let check_start = target.saturating_sub(spt - 1);
    let check_end = (target + spt).min(result.steps.len());
    for check in check_start..check_end {
        if check == slot_idx {
            continue;
        }
        let occupied = if lane == "secondary" {
            result.steps[check].secondary.is_some()
        } else {
            result.steps[check].primary.is_some()
        };
        if occupied {
            return None;
        }
    }

    let mut tile = if lane == "secondary" {
        result.steps[slot_idx].secondary.take()?
    } else {
        result.steps[slot_idx].primary.take()?
    };
    tile.is_manual_edit = true;
    if lane == "secondary" {
        result.steps[target].secondary = Some(tile);
    } else {
        result.steps[target].primary = Some(tile);
    }
    rebuild_result_stats(result);
    Some(target)
}

pub fn edit_insert_space(result: &mut ConversionResult, slot_idx: usize, count_slots: usize) -> bool {
    if count_slots == 0 || result.steps.is_empty() {
        return false;
    }
    let pos = slot_idx.min(result.steps.len());
    for _ in 0..count_slots {
        result.steps.insert(
            pos,
            GridStep {
                cell_index: 0,
                primary: None,
                secondary: None,
            },
        );
    }
    rebuild_result_stats(result);
    true
}

pub fn edit_delete_space(result: &mut ConversionResult, slot_idx: usize, count_slots: usize) -> bool {
    if slot_idx >= result.steps.len() || count_slots == 0 {
        return false;
    }
    let end = (slot_idx + count_slots).min(result.steps.len());
    for i in slot_idx..end {
        if !result.steps[i].is_empty() {
            return false;
        }
    }
    if result.slots_per_tile() == 2 && slot_idx > 0 && end < result.steps.len() {
        let left = &result.steps[slot_idx - 1];
        let right = &result.steps[end];
        if (left.primary.is_some() && right.primary.is_some())
            || (left.secondary.is_some() && right.secondary.is_some())
        {
            return false;
        }
    }
    result.steps.drain(slot_idx..end);
    rebuild_result_stats(result);
    true
}

pub fn format_text_blueprint(song_name: &str, result: &ConversionResult, label_mode: &str) -> String {
    let mode_str = if result.layout_mode == "dual" {
        "双列并排踩双音（沿两排中间接缝直行）"
    } else {
        "单直线音轨（1 格宽直行）"
    };
    let speed_str = if result.speed_mode == "run" {
        format!("跑步 ({:.2}s/20格 ≈ {:.2}格/秒)", RUN_SECONDS_PER_20, RUN_TILES_PER_SEC)
    } else {
        format!("走路 ({:.2}s/20格 ≈ {:.2}格/秒)", WALK_SECONDS_PER_20, WALK_TILES_PER_SEC)
    };
    let prec_str = if result.grid_unit < 0.75 {
        "支持半格间隔 (0.5 格精度)"
    } else {
        "整格对齐 (1 格精度)"
    };

    let mut lines = vec![
        format!("《星布谷地》音乐地砖铺设表 - {}", song_name),
        "=".repeat(64),
        format!("铺设模式：{} | 精度：{}", mode_str, prec_str),
        format!(
            "移动速度：{} | 每拍占 {} 格",
            speed_str,
            format_grid_num(result.effective_tiles_per_beat)
        ),
        format!(
            "曲速匹配：原曲 {:.1} BPM → 实际踩奏 {:.1} BPM ({:.2}x) | 耗时 {:.1} 秒",
            result.original_bpm, result.effective_bpm, result.tempo_ratio, result.estimated_duration_sec
        ),
        format!(
            "总长度：{} 格 | 音乐地砖：{} 块（主排 {} + 副排 {}）",
            format_grid_num(result.stats.total_length_tiles),
            result.stats.placed_tiles,
            result.stats.placed_primary_tiles,
            result.stats.placed_secondary_tiles
        ),
        format!(
            "移调：{:+} 半音 | 精准命中：{:.0}%",
            result.effective_transpose,
            result.stats.exact_ratio * 100.0
        ),
        String::new(),
        "【各类地砖所需数量（含双排合计）】".into(),
    ];

    let counts_str = TILE_SPECS
        .iter()
        .map(|s| {
            let lbl = match label_mode {
                "cn" => s.cn_name,
                "note" => s.note_name,
                _ => s.solfege,
            };
            format!("{}({})×{}", lbl, s.jianpu, result.stats.tile_counts[s.index])
        })
        .collect::<Vec<_>>()
        .join("  ");
    lines.push(counts_str);
    lines.push(String::new());
    lines.push("【铺设序列（括号内为两块地砖边缘之间空几格；紧贴不空格直接相连）】".into());

    let tok = |t: &PlacedTile| -> &'static str {
        let s = &TILE_SPECS[t.tile_index.min(7)];
        match label_mode {
            "jianpu" => s.jianpu,
            "solfege" => s.solfege,
            "note" => s.note_name,
            _ => s.cn_short,
        }
    };

    let active_steps: Vec<&GridStep> = result.steps.iter().filter(|s| !s.is_empty()).collect();
    let mut tokens: Vec<String> = Vec::new();
    let mut prev_end = 0.0f64;

    for step in &active_steps {
        let start = step.cell_index as f64 * result.grid_unit;
        let gap = start - prev_end;
        if gap > 1e-6 {
            tokens.push(format!("[空{}]", format_grid_num(gap)));
        }
        match (&step.primary, &step.secondary) {
            (Some(p), Some(s)) => {
                let tag = if step.is_black_key_dyad() { "♯" } else { "" };
                tokens.push(format!("({}+{}{})", tok(p), tok(s), tag));
            }
            (Some(p), None) => tokens.push(tok(p).into()),
            (None, Some(s)) => tokens.push(format!("(副:{})", tok(s))),
            (None, None) => {}
        }
        prev_end = start + 1.0;
    }

    for chunk in tokens.chunks(12) {
        lines.push(chunk.join(" -> "));
    }

    lines.push(String::new());
    lines.push("【逐砖位置清单（起点坐标从 0 格起算，每块砖宽 1 格）】".into());
    prev_end = 0.0;
    for (idx, step) in active_steps.iter().enumerate() {
        let pos = step.cell_index as f64 * result.grid_unit;
        let gap = pos - prev_end;
        let gap_str = if idx == 0 && pos < 1e-6 {
            "（起点）".into()
        } else if gap > 1e-6 {
            format!("（距上砖空 {} 格）", format_grid_num(gap))
        } else {
            "（紧贴上砖）".into()
        };
        let pos_str = format!("{:>5} 格", format_grid_num(pos));
        match (&step.primary, &step.secondary) {
            (Some(p), Some(s)) => {
                let ps = &TILE_SPECS[p.tile_index.min(7)];
                let ss = &TILE_SPECS[s.tile_index.min(7)];
                let kind = if step.is_black_key_dyad() { "黑键双砖模拟" } else { "双音和声" };
                lines.push(format!(
                    "位置 {} {:<14}: 主排[{}/{}] + 副排[{}/{}]  {}",
                    pos_str, gap_str, tok(p), ps.jianpu, tok(s), ss.jianpu, kind
                ));
            }
            (Some(p), None) => {
                let ps = &TILE_SPECS[p.tile_index.min(7)];
                let st = p.status_note();
                let info = if st == "精准命中" { String::new() } else { format!(" ({})", st) };
                lines.push(format!("位置 {} {:<14}: 主排[{}/{}]{}", pos_str, gap_str, tok(p), ps.jianpu, info));
            }
            (None, Some(s)) => {
                let ss = &TILE_SPECS[s.tile_index.min(7)];
                lines.push(format!("位置 {} {:<14}: 副排[{}/{}]", pos_str, gap_str, tok(s), ss.jianpu));
            }
            (None, None) => {}
        }
        prev_end = pos + 1.0;
    }

    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::midi_engine::build_sample_song;

    #[test]
    fn test_half_grid_walk_run_and_non_overlap() {
        assert_eq!(recommend_tiles_per_beat(120.0, "walk", true), 2.5);
        assert_eq!(recommend_tiles_per_beat(120.0, "walk", false), 3.0);
        assert_eq!(recommend_tiles_per_beat(120.0, "run", false), 4.0);

        let song = build_sample_song("twinkle");
        let cfg = ConversionConfig {
            allow_half_grid: true,
            auto_tiles_per_beat: false,
            tiles_per_beat: 2.5,
            ..Default::default()
        };
        let res = convert_midi_to_tiles(&song, &cfg);
        assert_eq!(res.grid_unit, 0.5);
        let placed: Vec<f64> = res
            .steps
            .iter()
            .filter_map(|s| s.primary.as_ref().map(|t| t.pos_tiles))
            .collect();
        assert_eq!(&placed[0..4], &[0.0, 2.5, 5.0, 7.5]);
        for w in placed.windows(2) {
            assert!(w[1] - w[0] >= 1.0 - 1e-6);
        }
    }

    #[test]
    fn test_dual_harmony_and_black_key_sim() {
        let song = build_sample_song("ode");
        let cfg = ConversionConfig {
            track_index: None,
            speed_mode: "run".into(),
            layout_mode: "dual".into(),
            dual_black_key_sim: true,
            auto_transpose: true,
            ..Default::default()
        };
        let res = convert_midi_to_tiles(&song, &cfg);
        assert_eq!(res.effective_transpose, -5);
        assert!(res.stats.harmony_dyad_steps >= 8);

        let cfg_bk = ConversionConfig {
            track_index: Some(0),
            layout_mode: "dual".into(),
            dual_black_key_sim: true,
            auto_transpose: false,
            manual_transpose: 0,
            ..Default::default()
        };
        let res_bk = convert_midi_to_tiles(&song, &cfg_bk);
        assert!(res_bk.stats.black_key_sim_steps > 0);
    }

    #[test]
    fn test_manual_editing_and_velocity_threshold() {
        let song = build_sample_song("ode");
        let thresh = suggest_velocity_threshold(&song.notes);
        assert!(thresh > 68 && thresh <= 96);

        let mut res = convert_midi_to_tiles(&song, &ConversionConfig::default());
        let orig_cnt = res.stats.placed_primary_tiles;
        assert!(edit_transpose_tile(&mut res, 0, "primary", 1).is_some());
        assert_eq!(edit_nudge_tile(&mut res, 0, "primary", 1), Some(1));
        assert!(edit_insert_space(&mut res, 0, 1));
        assert!(edit_delete_space(&mut res, 0, 1));
        assert!(edit_delete_tile(&mut res, 1, "primary"));
        assert_eq!(res.stats.placed_primary_tiles, orig_cnt - 1);
        assert!(edit_set_tile(&mut res, 0, "primary", 7));
        assert_eq!(res.stats.placed_primary_tiles, orig_cnt);
    }

    #[test]
    fn test_pitch_band_one_octave_and_leap_filter() {
        let song = build_sample_song("ode");
        // Ode has melody in 60..72 and bass in 48..53
        let cfg_all = ConversionConfig {
            track_index: None,
            ..Default::default()
        };
        let (lo, hi) = suggest_one_octave_band(&song, &cfg_all).expect("one octave band");
        assert!(hi - lo <= 12);
        assert!(lo >= 58, "expected upper melody band, got {lo}..{hi}");

        let cfg_band = ConversionConfig {
            track_index: None,
            pitch_min: Some(65),
            pitch_max: Some(72),
            ..Default::default()
        };
        let res = convert_midi_to_tiles(&song, &cfg_band);
        assert_eq!(res.stats.filtered_pitch_band_count, 17); // 16 bass notes + 1 low C4 filtered out!
        assert_eq!(res.stats.folded_count, 0); // strictly inside 1 octave -> zero octave folding!
        assert!((res.stats.exact_ratio - 1.0).abs() < 1e-6);

        // Test leap filter on interleaved low spikes
        let cfg_leap = ConversionConfig {
            track_index: None,
            filter_leap_accompaniment: true,
            ..Default::default()
        };
        let res_leap = convert_midi_to_tiles(&song, &cfg_leap);
        assert!(res_leap.stats.placed_primary_tiles > 40);
    }
}
