//! Pure-Rust 44.1 kHz WAV synthesizer for Original MIDI preview, 8-tile marimba/chime simulation,
//! dual-lane dyad resonance, and instant tile click audition.

use std::f32::consts::PI;

use crate::midi_engine::MidiNote;
use crate::tile_converter::{ConversionResult, TILE_SPECS};

pub const SAMPLE_RATE: u32 = 44100;
const SR_F32: f32 = SAMPLE_RATE as f32;

fn midi_to_freq(pitch: u8) -> f32 {
    440.0 * 2.0f32.powf((pitch as f32 - 69.0) / 12.0)
}

fn synth_piano_note(freq: f32, dur_sec: f32, velocity: f32) -> Vec<f32> {
    let release_sec = 0.28f32;
    let total_sec = (dur_sec.max(0.08) + release_sec).min(4.0);
    let n = (total_sec * SR_F32) as usize;
    let mut out = vec![0.0f32; n];

    let omega = 2.0 * PI * freq;
    let attack_n = ((0.008 * SR_F32) as usize).max(1);
    let hold_n = ((dur_sec.max(0.06) * SR_F32) as usize).min(n);
    let gain = 0.16 * (0.35 + 0.65 * velocity.clamp(0.0, 1.0));

    for (i, sample) in out.iter_mut().enumerate() {
        let t = i as f32 / SR_F32;
        let w = (omega * t).sin()
            + 0.32 * (2.0 * omega * t).sin() * (-3.2 * t).exp()
            + 0.12 * (3.0 * omega * t).sin() * (-5.5 * t).exp()
            + 0.05 * (4.0 * omega * t).sin() * (-8.0 * t).exp();

        let mut env = (-1.6 * t).exp();
        if i < attack_n {
            env *= i as f32 / attack_n as f32;
        }
        if i >= hold_n && n > hold_n {
            let rel_t = (i - hold_n) as f32 / (n - hold_n) as f32;
            env *= (-6.0 * rel_t).exp() * (1.0 - rel_t);
        }
        *sample = w * env * gain;
    }
    out
}

fn synth_tile_note(freq: f32) -> Vec<f32> {
    // Clean, pure, dry 《星布谷地》 music floor tile tone:
    // Soft cosine bloom, pure singing fundamental, warm octave body, subtle initial chime,
    // and clean 1.35s natural decay (zero comb-reverb hum or ear fatigue).
    let total_sec = 1.35f32;
    let n = (total_sec * SR_F32) as usize;
    let mut out = vec![0.0f32; n];

    let omega = 2.0 * PI * freq;
    let attack_n = ((0.010 * SR_F32) as usize).max(1);
    let tail_n = ((0.050 * SR_F32) as usize).min(n);
    let pitch_decay_scale = (freq / 261.63).powf(0.20);

    for (i, sample) in out.iter_mut().enumerate() {
        let t = i as f32 / SR_F32;

        // Clean pure fundamental with natural decay (no beating/buzz)
        let f1 = (omega * t).sin() * (-2.65 * pitch_decay_scale * t).exp();
        // Warm octave body & gentle 3rd partial
        let f2 = 0.22 * (2.0 * omega * t).sin() * (-5.2 * pitch_decay_scale * t).exp();
        let f3 = 0.065 * (3.0 * omega * t).sin() * (-9.5 * pitch_decay_scale * t).exp();
        // Subtle glassy attack shimmer (decays quickly so zero ringing hum)
        let shimmer = 0.032 * (4.0 * omega * t).sin() * (-20.0 * t).exp();

        let mut sig = (f1 + f2 + f3 + shimmer) * 0.22;

        if i < attack_n {
            let x = i as f32 / attack_n as f32;
            sig *= 0.5 - 0.5 * (PI * x).cos();
        }
        if i >= n - tail_n {
            let x = (n - i) as f32 / tail_n as f32;
            sig *= x * x;
        }
        *sample = sig;
    }
    out
}

fn synth_footstep(is_tile: bool) -> Vec<f32> {
    let n = (0.045 * SR_F32) as usize;
    let mut out = vec![0.0f32; n];
    let base_freq = if is_tile { 240.0f32 } else { 175.0f32 };
    let amp = if is_tile { 0.06f32 } else { 0.095f32 };
    let attack_n = ((0.002 * SR_F32) as usize).max(1);
    let mut phase = 0.0f32;

    for (i, sample) in out.iter_mut().enumerate() {
        let t = i as f32 / SR_F32;
        let inst_freq = base_freq * (-28.0 * t).exp();
        phase += 2.0 * PI * inst_freq / SR_F32;
        let mut env = (-65.0 * t).exp();
        if i < attack_n {
            env *= i as f32 / attack_n as f32;
        }
        *sample = phase.sin() * env * amp;
    }
    out
}

fn encode_wav_pcm16(mix: &[f32]) -> Vec<u8> {
    if mix.is_empty() {
        return Vec::new();
    }
    let peak = mix.iter().fold(0.0f32, |m, &s| m.max(s.abs()));
    let ceiling = 0.72f32;
    let need_limit = peak > ceiling;
    let norm = if need_limit { (peak / ceiling).max(1.0) } else { 1.0 };

    let data_bytes = (mix.len() * 2) as u32;
    let mut wav = Vec::with_capacity(44 + data_bytes as usize);

    // RIFF WAV header (mono, 44.1 kHz, 16-bit PCM)
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data_bytes).to_le_bytes());
    wav.extend_from_slice(b"WAVE");
    wav.extend_from_slice(b"fmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
    wav.extend_from_slice(&1u16.to_le_bytes()); // Mono
    wav.extend_from_slice(&SAMPLE_RATE.to_le_bytes());
    wav.extend_from_slice(&(SAMPLE_RATE * 2).to_le_bytes()); // Byte rate
    wav.extend_from_slice(&2u16.to_le_bytes()); // Block align
    wav.extend_from_slice(&16u16.to_le_bytes()); // Bits per sample
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_bytes.to_le_bytes());

    for &s in mix {
        let limited = if need_limit {
            (s / norm).tanh() * ceiling
        } else {
            s
        };
        let i16_val = (limited * 32767.0).clamp(-32768.0, 32767.0) as i16;
        wav.extend_from_slice(&i16_val.to_le_bytes());
    }
    wav
}

pub fn render_original_clip_wav(
    notes: &[MidiNote],
    origin_sec: f64,
    tempo_ratio: f64,
) -> (Vec<u8>, f64) {
    if notes.is_empty() {
        return (Vec::new(), 0.0);
    }
    let ratio = tempo_ratio.clamp(0.25, 4.0);
    let max_end = notes
        .iter()
        .map(|n| ((n.end_sec - origin_sec) / ratio).max(0.08))
        .fold(0.0f64, f64::max);
    let total_sec = max_end + 0.45;
    let total_samples = (total_sec * SAMPLE_RATE as f64).ceil() as usize;
    let mut mix = vec![0.0f32; total_samples];

    for n in notes {
        let start_s = ((n.start_sec - origin_sec) / ratio).max(0.0);
        let dur_s = ((n.end_sec - n.start_sec) / ratio).max(0.06);
        let idx = (start_s * SAMPLE_RATE as f64) as usize;
        let tone = synth_piano_note(midi_to_freq(n.pitch), dur_s as f32, n.velocity as f32 / 127.0);
        let end_idx = (idx + tone.len()).min(total_samples);
        for (dst, &src) in mix[idx..end_idx].iter_mut().zip(tone.iter()) {
            *dst += src;
        }
    }

    (encode_wav_pcm16(&mix), total_sec)
}

pub fn render_tile_simulation_wav(
    result: &ConversionResult,
    include_footsteps: bool,
) -> (Vec<u8>, f64) {
    if result.steps.is_empty()
        || result.effective_tiles_per_sec <= 0.0
        || result.stats.total_length_tiles <= 0.0
    {
        return (Vec::new(), 0.0);
    }

    let tps = result.effective_tiles_per_sec;
    let total_tiles = result.stats.total_length_tiles;
    let total_sec = (total_tiles / tps) + 1.45;
    let total_samples = (total_sec * SAMPLE_RATE as f64).ceil() as usize;
    let mut mix = vec![0.0f32; total_samples];

    let voices: Vec<Vec<f32>> = TILE_SPECS
        .iter()
        .map(|s| synth_tile_note(midi_to_freq(s.midi_pitch)))
        .collect();
    let step_tile = synth_footstep(true);
    let step_empty = synth_footstep(false);

    if include_footsteps {
        let n_full = total_tiles.ceil() as usize;
        for k in 0..n_full {
            let idx = ((k as f64 / tps) * SAMPLE_RATE as f64) as usize;
            let end_idx = (idx + step_empty.len()).min(total_samples);
            for (dst, &src) in mix[idx..end_idx].iter_mut().zip(step_empty.iter()) {
                *dst += src;
            }
        }
    }

    let unit = result.grid_unit;
    for step in &result.steps {
        if step.is_empty() {
            continue;
        }
        let pos_tiles = step.cell_index as f64 * unit;
        let idx = ((pos_tiles / tps) * SAMPLE_RATE as f64) as usize;

        if include_footsteps {
            let end_idx = (idx + step_tile.len()).min(total_samples);
            for (dst, &src) in mix[idx..end_idx].iter_mut().zip(step_tile.iter()) {
                *dst += src * 0.5;
            }
        }

        match (&step.primary, &step.secondary) {
            (Some(p), Some(s)) => {
                let v1 = &voices[p.tile_index.min(7)];
                let v2 = &voices[s.tile_index.min(7)];
                let (g1, g2) = if step.is_black_key_dyad() {
                    (0.76f32, 0.76f32)
                } else {
                    (0.86f32, 0.70f32)
                };
                let end_idx = (idx + v1.len()).min(total_samples);
                for (k, dst) in mix[idx..end_idx].iter_mut().enumerate() {
                    *dst += v1[k] * g1 + v2[k] * g2;
                }
            }
            (Some(single), None) | (None, Some(single)) => {
                let v = &voices[single.tile_index.min(7)];
                let end_idx = (idx + v.len()).min(total_samples);
                for (dst, &src) in mix[idx..end_idx].iter_mut().zip(v.iter()) {
                    *dst += src;
                }
            }
            (None, None) => {}
        }
    }

    (encode_wav_pcm16(&mix), total_sec)
}

pub fn render_tile_dyad_wav(tile_indices: &[usize]) -> Vec<u8> {
    if tile_indices.is_empty() {
        return Vec::new();
    }
    if tile_indices.len() == 1 {
        let spec = TILE_SPECS[tile_indices[0].min(7)];
        return encode_wav_pcm16(&synth_tile_note(midi_to_freq(spec.midi_pitch)));
    }
    let v1 = synth_tile_note(midi_to_freq(TILE_SPECS[tile_indices[0].min(7)].midi_pitch));
    let v2 = synth_tile_note(midi_to_freq(TILE_SPECS[tile_indices[1].min(7)].midi_pitch));
    let mix: Vec<f32> = v1.iter().zip(v2.iter()).map(|(&a, &b)| a * 0.72 + b * 0.72).collect();
    encode_wav_pcm16(&mix)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::midi_engine::build_sample_song;
    use crate::tile_converter::{convert_midi_to_tiles, ConversionConfig};

    #[test]
    fn test_wav_synthesis() {
        let song = build_sample_song("ode");
        let res = convert_midi_to_tiles(&song, &ConversionConfig::default());
        let (wav_tiles, dur_tiles) = render_tile_simulation_wav(&res, true);
        assert!(wav_tiles.starts_with(b"RIFF"));
        assert!(wav_tiles.len() > 44100);
        assert!(dur_tiles > 5.0);

        let (wav_orig, dur_orig) = render_original_clip_wav(&res.clip_notes, res.clip_origin_sec, res.tempo_ratio);
        assert!(wav_orig.starts_with(b"RIFF"));
        assert!((dur_tiles - dur_orig).abs() < 3.0);

        let dyad = render_tile_dyad_wav(&[3, 4]);
        assert!(dyad.starts_with(b"RIFF"));
    }
}
