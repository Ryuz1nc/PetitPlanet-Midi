//! Tempo-accurate MIDI file parser (via `midly`) and built-in demo songs.

use std::collections::HashMap;
use std::path::Path;

use midly::{MetaMessage, MidiMessage, Smf, Timing, TrackEventKind};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MidiNote {
    pub start_tick: u64,
    pub end_tick: u64,
    pub start_sec: f64,
    pub end_sec: f64,
    pub start_beat: f64,
    pub end_beat: f64,
    pub pitch: u8,
    pub velocity: u8,
    pub channel: u8,
    pub track_index: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrackInfo {
    pub index: usize,
    pub name: String,
    pub note_count: usize,
    pub is_percussion: bool,
    pub min_pitch: u8,
    pub max_pitch: u8,
    pub label: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TempoPoint {
    pub tick: u64,
    pub tempo_us: u32,
    pub sec: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TimeSigPoint {
    pub tick: u64,
    pub numerator: u8,
    pub denominator: u8,
    pub start_bar: f64,
}

impl TimeSigPoint {
    pub fn beats_per_bar(&self) -> f64 {
        (self.numerator as f64) * (4.0 / (self.denominator.max(1) as f64))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MidiSong {
    pub name: String,
    pub path: Option<String>,
    pub ticks_per_beat: u32,
    pub duration_sec: f64,
    pub total_beats: f64,
    pub total_bars: f64,
    pub primary_bpm: f64,
    pub tracks: Vec<TrackInfo>,
    pub notes: Vec<MidiNote>,
    pub tempo_map: Vec<TempoPoint>,
    pub time_sig_map: Vec<TimeSigPoint>,
}

impl MidiSong {
    pub fn tick_to_sec(&self, tick: f64) -> f64 {
        let tpb = self.ticks_per_beat.max(1) as f64;
        if self.tempo_map.is_empty() {
            return (tick / tpb) * 0.5;
        }
        let mut prev = &self.tempo_map[0];
        for pt in &self.tempo_map[1..] {
            if tick < pt.tick as f64 {
                break;
            }
            prev = pt;
        }
        let dt_ticks = tick - prev.tick as f64;
        prev.sec + (dt_ticks / tpb) * (prev.tempo_us as f64 / 1_000_000.0)
    }

    pub fn sec_to_tick(&self, sec: f64) -> f64 {
        if sec <= 0.0 {
            return 0.0;
        }
        let tpb = self.ticks_per_beat.max(1) as f64;
        if self.tempo_map.is_empty() {
            return (sec / 0.5) * tpb;
        }
        let mut prev = &self.tempo_map[0];
        for pt in &self.tempo_map[1..] {
            if sec < pt.sec {
                break;
            }
            prev = pt;
        }
        let dt_sec = sec - prev.sec;
        let sec_per_tick = (prev.tempo_us as f64 / 1_000_000.0) / tpb;
        prev.tick as f64 + dt_sec / sec_per_tick.max(1e-12)
    }

    pub fn sec_to_beat(&self, sec: f64) -> f64 {
        self.sec_to_tick(sec) / (self.ticks_per_beat.max(1) as f64)
    }

    pub fn tick_to_bar(&self, tick: f64) -> f64 {
        let tpb = self.ticks_per_beat.max(1) as f64;
        if self.time_sig_map.is_empty() {
            return 1.0 + (tick / tpb) / 4.0;
        }
        let mut prev = &self.time_sig_map[0];
        for ts in &self.time_sig_map[1..] {
            if tick < ts.tick as f64 {
                break;
            }
            prev = ts;
        }
        let dt_beats = (tick - prev.tick as f64) / tpb;
        1.0 + prev.start_bar + dt_beats / prev.beats_per_bar().max(0.25)
    }

    pub fn bar_to_tick(&self, bar_1based: f64) -> f64 {
        let bar0 = (bar_1based - 1.0).max(0.0);
        let tpb = self.ticks_per_beat.max(1) as f64;
        if self.time_sig_map.is_empty() {
            return bar0 * 4.0 * tpb;
        }
        let mut prev = &self.time_sig_map[0];
        for ts in &self.time_sig_map[1..] {
            if bar0 < ts.start_bar {
                break;
            }
            prev = ts;
        }
        let d_bars = bar0 - prev.start_bar;
        prev.tick as f64 + d_bars * prev.beats_per_bar() * tpb
    }

    pub fn sec_to_bar(&self, sec: f64) -> f64 {
        self.tick_to_bar(self.sec_to_tick(sec))
    }

    pub fn bar_to_sec(&self, bar_1based: f64) -> f64 {
        self.tick_to_sec(self.bar_to_tick(bar_1based))
            .clamp(0.0, self.duration_sec)
    }

    pub fn get_notes(
        &self,
        track_index: Option<usize>,
        start_sec: f64,
        end_sec: Option<f64>,
        exclude_percussion: bool,
    ) -> Vec<MidiNote> {
        self.notes
            .iter()
            .filter(|note| {
                if let Some(ti) = track_index {
                    if note.track_index != ti {
                        return false;
                    }
                } else if exclude_percussion && note.channel == 9 {
                    return false;
                }
                if note.start_sec < start_sec - 1e-6 {
                    return false;
                }
                if let Some(es) = end_sec {
                    if note.start_sec > es + 1e-6 {
                        return false;
                    }
                }
                true
            })
            .cloned()
            .collect()
    }
}

pub fn load_midi_file(path: &Path) -> Result<MidiSong, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("读取文件失败: {e}"))?;
    let name = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Untitled")
        .to_string();
    parse_midi_bytes(&bytes, name, Some(path.to_string_lossy().to_string()))
}

pub fn parse_midi_bytes(
    bytes: &[u8],
    name: String,
    path: Option<String>,
) -> Result<MidiSong, String> {
    let smf = Smf::parse(bytes).map_err(|e| format!("MIDI 解析失败: {e}"))?;
    let tpb: u32 = match smf.header.timing {
        Timing::Metrical(t) => t.as_int().max(1) as u32,
        Timing::Timecode(fps, sub) => ((fps.as_f32() * sub as f32).round() as u32).max(1),
    };
    let tpb_f = tpb as f64;

    // 1. Collect tempo and time signature events globally
    let mut raw_tempos: Vec<(u64, u32)> = Vec::new();
    let mut raw_sigs: Vec<(u64, u8, u8)> = Vec::new();

    for track in &smf.tracks {
        let mut abs_tick: u64 = 0;
        for ev in track {
            abs_tick += ev.delta.as_int() as u64;
            if let TrackEventKind::Meta(meta) = ev.kind {
                match meta {
                    MetaMessage::Tempo(t) => raw_tempos.push((abs_tick, t.as_int().max(1))),
                    MetaMessage::TimeSignature(num, den_pow, _, _) => {
                        let den = 1u8.checked_shl(den_pow as u32).unwrap_or(4).max(1);
                        raw_sigs.push((abs_tick, num.max(1), den));
                    }
                    _ => {}
                }
            }
        }
    }

    raw_tempos.sort_by_key(|x| x.0);
    let mut dedup_tempos: Vec<(u64, u32)> = Vec::new();
    for (tick, tempo) in raw_tempos {
        if let Some(last) = dedup_tempos.last_mut() {
            if last.0 == tick {
                last.1 = tempo;
                continue;
            }
        }
        dedup_tempos.push((tick, tempo));
    }
    if dedup_tempos.is_empty() || dedup_tempos[0].0 > 0 {
        dedup_tempos.insert(0, (0, 500_000));
    }

    let mut tempo_map: Vec<TempoPoint> = Vec::with_capacity(dedup_tempos.len());
    let mut acc_sec = 0.0f64;
    for (i, &(tick, tempo_us)) in dedup_tempos.iter().enumerate() {
        if i > 0 {
            let (prev_tick, prev_tempo) = dedup_tempos[i - 1];
            acc_sec += ((tick - prev_tick) as f64 / tpb_f) * (prev_tempo as f64 / 1_000_000.0);
        }
        tempo_map.push(TempoPoint {
            tick,
            tempo_us,
            sec: acc_sec,
        });
    }

    let tick_to_sec = |tick: u64| -> f64 {
        let mut prev = &tempo_map[0];
        for pt in &tempo_map[1..] {
            if tick < pt.tick {
                break;
            }
            prev = pt;
        }
        prev.sec + ((tick - prev.tick) as f64 / tpb_f) * (prev.tempo_us as f64 / 1_000_000.0)
    };

    raw_sigs.sort_by_key(|x| x.0);
    let mut dedup_sigs: Vec<(u64, u8, u8)> = Vec::new();
    for (tick, num, den) in raw_sigs {
        if let Some(last) = dedup_sigs.last_mut() {
            if last.0 == tick {
                *last = (tick, num, den);
                continue;
            }
        }
        dedup_sigs.push((tick, num, den));
    }
    if dedup_sigs.is_empty() || dedup_sigs[0].0 > 0 {
        dedup_sigs.insert(0, (0, 4, 4));
    }

    let mut time_sig_map: Vec<TimeSigPoint> = Vec::with_capacity(dedup_sigs.len());
    let mut acc_bars = 0.0f64;
    for (i, &(tick, num, den)) in dedup_sigs.iter().enumerate() {
        if i > 0 {
            let (prev_tick, prev_num, prev_den) = dedup_sigs[i - 1];
            let prev_bpb = (prev_num as f64) * (4.0 / prev_den.max(1) as f64);
            acc_bars += ((tick - prev_tick) as f64 / tpb_f) / prev_bpb.max(0.25);
        }
        time_sig_map.push(TimeSigPoint {
            tick,
            numerator: num,
            denominator: den,
            start_bar: acc_bars,
        });
    }

    // 2. Extract note events per track
    let mut all_notes: Vec<MidiNote> = Vec::new();
    let mut tracks_info: Vec<TrackInfo> = Vec::new();
    let mut max_tick: u64 = 0;

    for (t_idx, track) in smf.tracks.iter().enumerate() {
        let mut abs_tick: u64 = 0;
        let mut track_name = format!("Track {}", t_idx + 1);
        let mut active: HashMap<(u8, u8), Vec<(u64, u8)>> = HashMap::new();
        let mut track_notes: Vec<MidiNote> = Vec::new();
        let mut channels_seen: Vec<u8> = Vec::new();

        for ev in track {
            abs_tick += ev.delta.as_int() as u64;
            if abs_tick > max_tick {
                max_tick = abs_tick;
            }
            match ev.kind {
                TrackEventKind::Meta(MetaMessage::TrackName(raw)) => {
                    let decoded = String::from_utf8_lossy(raw).trim().to_string();
                    if !decoded.is_empty() {
                        track_name = decoded;
                    }
                }
                TrackEventKind::Midi { channel, message } => {
                    let ch = channel.as_int();
                    match message {
                        MidiMessage::NoteOn { key, vel } if vel.as_int() > 0 => {
                            if !channels_seen.contains(&ch) {
                                channels_seen.push(ch);
                            }
                            active
                                .entry((ch, key.as_int()))
                                .or_default()
                                .push((abs_tick, vel.as_int()));
                        }
                        MidiMessage::NoteOff { key, .. }
                        | MidiMessage::NoteOn { key, .. } => {
                            if let Some(stack) = active.get_mut(&(ch, key.as_int())) {
                                if !stack.is_empty() {
                                    let (start_t, vel) = stack.remove(0);
                                    let end_t = abs_tick.max(start_t + 1);
                                    track_notes.push(MidiNote {
                                        start_tick: start_t,
                                        end_tick: end_t,
                                        start_sec: tick_to_sec(start_t),
                                        end_sec: tick_to_sec(end_t),
                                        start_beat: start_t as f64 / tpb_f,
                                        end_beat: end_t as f64 / tpb_f,
                                        pitch: key.as_int(),
                                        velocity: vel,
                                        channel: ch,
                                        track_index: t_idx,
                                    });
                                }
                            }
                        }
                        _ => {}
                    }
                }
                _ => {}
            }
        }

        for ((ch, pitch), stack) in active {
            for (start_t, vel) in stack {
                let end_t = abs_tick.max(start_t + (tpb as u64 / 2).max(1));
                track_notes.push(MidiNote {
                    start_tick: start_t,
                    end_tick: end_t,
                    start_sec: tick_to_sec(start_t),
                    end_sec: tick_to_sec(end_t),
                    start_beat: start_t as f64 / tpb_f,
                    end_beat: end_t as f64 / tpb_f,
                    pitch,
                    velocity: vel,
                    channel: ch,
                    track_index: t_idx,
                });
            }
        }

        if !track_notes.is_empty() {
            let min_pitch = track_notes.iter().map(|n| n.pitch).min().unwrap_or(60);
            let max_pitch = track_notes.iter().map(|n| n.pitch).max().unwrap_or(72);
            let is_percussion = channels_seen.len() == 1 && channels_seen[0] == 9;
            let tag = if is_percussion { " [打击乐]" } else { "" };
            let label = format!(
                "音轨 {}: {}{} ({} 音)",
                t_idx + 1,
                track_name,
                tag,
                track_notes.len()
            );
            tracks_info.push(TrackInfo {
                index: t_idx,
                name: track_name,
                note_count: track_notes.len(),
                is_percussion,
                min_pitch,
                max_pitch,
                label,
            });
            all_notes.extend(track_notes);
        }
    }

    all_notes.sort_by(|a, b| a.start_tick.cmp(&b.start_tick).then(b.pitch.cmp(&a.pitch)));

    let duration_sec = all_notes
        .iter()
        .map(|n| n.end_sec)
        .fold(0.0f64, f64::max)
        .max(tick_to_sec(max_tick))
        .max(0.5);
    let total_beats = all_notes
        .iter()
        .map(|n| n.end_beat)
        .fold(0.0f64, f64::max)
        .max(max_tick as f64 / tpb_f);

    // Duration-weighted primary BPM
    let mut bpm_weights: HashMap<u32, f64> = HashMap::new();
    for (i, pt) in tempo_map.iter().enumerate() {
        let next_sec = tempo_map
            .get(i + 1)
            .map(|n| n.sec)
            .unwrap_or(duration_sec);
        let w = (next_sec - pt.sec).max(0.0);
        *bpm_weights.entry(pt.tempo_us).or_insert(0.0) += w;
    }
    let dominant_tempo = bpm_weights
        .into_iter()
        .max_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal))
        .map(|(t, _)| t)
        .unwrap_or(500_000);
    let primary_bpm = ((60_000_000.0 / dominant_tempo as f64) * 100.0).round() / 100.0;

    let mut song = MidiSong {
        name,
        path,
        ticks_per_beat: tpb,
        duration_sec,
        total_beats,
        total_bars: 1.0,
        primary_bpm,
        tracks: tracks_info,
        notes: all_notes,
        tempo_map,
        time_sig_map,
    };
    song.total_bars = song.sec_to_bar(song.duration_sec);
    Ok(song)
}

/// Build built-in sample songs directly in memory without requiring external files.
pub fn build_sample_song(sample_id: &str) -> MidiSong {
    let tpb: u32 = 480;
    let tpb_f = tpb as f64;

    let (name, bpm, melody, chords): (&str, f64, Vec<(Option<u8>, f64)>, Vec<(u8, f64)>) =
        match sample_id {
            "twinkle" => (
                "示例_小星星_C大调",
                112.0,
                vec![
                    (Some(60), 1.0), (Some(60), 1.0), (Some(67), 1.0), (Some(67), 1.0),
                    (Some(69), 1.0), (Some(69), 1.0), (Some(67), 2.0),
                    (Some(65), 1.0), (Some(65), 1.0), (Some(64), 1.0), (Some(64), 1.0),
                    (Some(62), 1.0), (Some(62), 1.0), (Some(60), 2.0),
                    (Some(67), 1.0), (Some(67), 1.0), (Some(65), 1.0), (Some(65), 1.0),
                    (Some(64), 1.0), (Some(64), 1.0), (Some(62), 2.0),
                    (Some(67), 1.0), (Some(67), 1.0), (Some(65), 1.0), (Some(65), 1.0),
                    (Some(64), 1.0), (Some(64), 1.0), (Some(62), 2.0),
                    (Some(60), 1.0), (Some(60), 1.0), (Some(67), 1.0), (Some(67), 1.0),
                    (Some(69), 1.0), (Some(69), 1.0), (Some(67), 2.0),
                    (Some(65), 1.0), (Some(65), 1.0), (Some(64), 1.0), (Some(64), 1.0),
                    (Some(62), 1.0), (Some(62), 1.0), (Some(60), 2.0),
                ],
                vec![],
            ),
            "canon" => (
                "示例_卡农旋律_D大调剪辑演示",
                104.0,
                vec![
                    (Some(78), 2.0), (Some(76), 2.0), (Some(74), 2.0), (Some(73), 2.0),
                    (Some(71), 2.0), (Some(69), 2.0), (Some(71), 2.0), (Some(73), 2.0),
                    (Some(74), 1.0), (Some(78), 1.0), (Some(76), 1.0), (Some(73), 1.0),
                    (Some(74), 1.0), (Some(71), 1.0), (Some(69), 1.0), (Some(66), 1.0),
                    (Some(67), 1.0), (Some(69), 1.0), (Some(71), 1.0), (Some(69), 1.0),
                    (Some(67), 1.0), (Some(66), 1.0), (Some(64), 2.0),
                    (Some(74), 0.5), (Some(73), 0.5), (Some(74), 0.5), (Some(62), 0.5),
                    (Some(61), 0.5), (Some(69), 0.5), (Some(64), 0.5), (Some(66), 0.5),
                    (Some(62), 0.5), (Some(74), 0.5), (Some(73), 0.5), (Some(71), 0.5),
                    (Some(73), 0.5), (Some(78), 0.5), (Some(81), 0.5), (Some(83), 0.5),
                    (Some(79), 0.5), (Some(78), 0.5), (Some(76), 0.5), (Some(79), 0.5),
                    (Some(78), 0.5), (Some(76), 0.5), (Some(74), 0.5), (Some(73), 0.5),
                    (Some(71), 0.5), (Some(69), 0.5), (Some(67), 0.5), (Some(66), 0.5),
                    (Some(64), 0.5), (Some(67), 0.5), (Some(66), 0.5), (Some(64), 0.5),
                    (Some(62), 2.0), (None, 2.0),
                ],
                vec![
                    (50, 2.0), (45, 2.0), (47, 2.0), (42, 2.0),
                    (43, 2.0), (38, 2.0), (43, 2.0), (45, 2.0),
                    (50, 2.0), (45, 2.0), (47, 2.0), (42, 2.0),
                    (43, 2.0), (38, 2.0), (43, 2.0), (45, 2.0),
                    (50, 2.0), (45, 2.0), (47, 2.0), (42, 2.0),
                    (43, 2.0), (38, 2.0), (43, 2.0), (45, 2.0),
                    (50, 4.0),
                ],
            ),
            _ => (
                "示例_欢乐颂_F大调双轨演示",
                120.0,
                vec![
                    (Some(69), 1.0), (Some(69), 1.0), (Some(70), 1.0), (Some(72), 1.0),
                    (Some(72), 1.0), (Some(70), 1.0), (Some(69), 1.0), (Some(67), 1.0),
                    (Some(65), 1.0), (Some(65), 1.0), (Some(67), 1.0), (Some(69), 1.0),
                    (Some(69), 1.5), (Some(67), 0.5), (Some(67), 2.0),
                    (Some(69), 1.0), (Some(69), 1.0), (Some(70), 1.0), (Some(72), 1.0),
                    (Some(72), 1.0), (Some(70), 1.0), (Some(69), 1.0), (Some(67), 1.0),
                    (Some(65), 1.0), (Some(65), 1.0), (Some(67), 1.0), (Some(69), 1.0),
                    (Some(67), 1.5), (Some(65), 0.5), (Some(65), 2.0),
                    (Some(67), 1.0), (Some(67), 1.0), (Some(69), 1.0), (Some(65), 1.0),
                    (Some(67), 1.0), (Some(69), 0.5), (Some(70), 0.5), (Some(69), 1.0), (Some(65), 1.0),
                    (Some(67), 1.0), (Some(69), 0.5), (Some(70), 0.5), (Some(69), 1.0), (Some(67), 1.0),
                    (Some(65), 1.0), (Some(67), 1.0), (Some(60), 2.0),
                    (Some(69), 1.0), (Some(69), 1.0), (Some(70), 1.0), (Some(72), 1.0),
                    (Some(72), 1.0), (Some(70), 1.0), (Some(69), 1.0), (Some(67), 1.0),
                    (Some(65), 1.0), (Some(65), 1.0), (Some(67), 1.0), (Some(69), 1.0),
                    (Some(67), 1.5), (Some(65), 0.5), (Some(65), 2.0),
                ],
                vec![
                    (53, 4.0), (48, 4.0), (53, 4.0), (48, 4.0),
                    (53, 4.0), (48, 4.0), (53, 4.0), (53, 4.0),
                    (48, 4.0), (53, 4.0), (48, 4.0), (48, 4.0),
                    (53, 4.0), (48, 4.0), (53, 4.0), (53, 4.0),
                ],
            ),
        };

    let tempo_us = (60_000_000.0 / bpm).round() as u32;
    let sec_per_beat = 60.0 / bpm;

    let mut notes = Vec::new();
    let mut tracks = Vec::new();

    // Track 0: Melody
    let mut cur_beat = 0.0;
    let mut mel_notes = Vec::new();
    for (pitch_opt, dur) in melody {
        if let Some(p) = pitch_opt {
            let st_tick = (cur_beat * tpb_f).round() as u64;
            let en_beat = cur_beat + dur * 0.9;
            let en_tick = (en_beat * tpb_f).round() as u64;
            mel_notes.push(MidiNote {
                start_tick: st_tick,
                end_tick: en_tick,
                start_sec: cur_beat * sec_per_beat,
                end_sec: en_beat * sec_per_beat,
                start_beat: cur_beat,
                end_beat: en_beat,
                pitch: p,
                velocity: 96,
                channel: 0,
                track_index: 0,
            });
        }
        cur_beat += dur;
    }
    if !mel_notes.is_empty() {
        let min_p = mel_notes.iter().map(|n| n.pitch).min().unwrap_or(60);
        let max_p = mel_notes.iter().map(|n| n.pitch).max().unwrap_or(72);
        tracks.push(TrackInfo {
            index: 0,
            name: "Melody".into(),
            note_count: mel_notes.len(),
            is_percussion: false,
            min_pitch: min_p,
            max_pitch: max_p,
            label: format!("音轨 1: Melody ({} 音)", mel_notes.len()),
        });
        notes.extend(mel_notes);
    }

    // Track 1: Accompaniment
    if !chords.is_empty() {
        let mut c_beat = 0.0;
        let mut ch_notes = Vec::new();
        for (p, dur) in chords {
            let st_tick = (c_beat * tpb_f).round() as u64;
            let en_beat = c_beat + dur * 0.92;
            let en_tick = (en_beat * tpb_f).round() as u64;
            ch_notes.push(MidiNote {
                start_tick: st_tick,
                end_tick: en_tick,
                start_sec: c_beat * sec_per_beat,
                end_sec: en_beat * sec_per_beat,
                start_beat: c_beat,
                end_beat: en_beat,
                pitch: p,
                velocity: 68,
                channel: 1,
                track_index: 1,
            });
            c_beat += dur;
        }
        let min_p = ch_notes.iter().map(|n| n.pitch).min().unwrap_or(48);
        let max_p = ch_notes.iter().map(|n| n.pitch).max().unwrap_or(60);
        tracks.push(TrackInfo {
            index: 1,
            name: "Accompaniment".into(),
            note_count: ch_notes.len(),
            is_percussion: false,
            min_pitch: min_p,
            max_pitch: max_p,
            label: format!("音轨 2: Accompaniment ({} 音)", ch_notes.len()),
        });
        notes.extend(ch_notes);
    }

    notes.sort_by(|a, b| a.start_tick.cmp(&b.start_tick).then(b.pitch.cmp(&a.pitch)));
    let duration_sec = notes.iter().map(|n| n.end_sec).fold(0.5f64, f64::max);
    let total_beats = notes.iter().map(|n| n.end_beat).fold(1.0f64, f64::max);

    let mut song = MidiSong {
        name: name.into(),
        path: None,
        ticks_per_beat: tpb,
        duration_sec,
        total_beats,
        total_bars: 1.0,
        primary_bpm: bpm,
        tracks,
        notes,
        tempo_map: vec![TempoPoint {
            tick: 0,
            tempo_us,
            sec: 0.0,
        }],
        time_sig_map: vec![TimeSigPoint {
            tick: 0,
            numerator: 4,
            denominator: 4,
            start_bar: 0.0,
        }],
    };
    song.total_bars = song.sec_to_bar(song.duration_sec);
    song
}
