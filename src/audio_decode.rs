//! Pure-Rust audio file decoding (MP3 / WAV / FLAC / OGG / M4A) via `symphonia`,
//! waveform peak extraction, resampling (44.1 kHz / 22.05 kHz), and WAV encoding.

use std::fs::File;
use std::path::Path;

use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::DecoderOptions;
use symphonia::core::errors::Error as SymphError;
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;

pub const WORK_SAMPLE_RATE: u32 = 44100;
pub const BASIC_PITCH_SR: u32 = 22050;

#[derive(Debug, Clone)]
pub struct DecodedAudio {
    pub name: String,
    pub path: String,
    pub sample_rate: u32, // Always normalized to 44100 Hz
    pub left: Vec<f32>,
    pub right: Vec<f32>,
    pub duration_sec: f64,
}

impl DecodedAudio {
    pub fn slice_range(&self, start_sec: f64, end_sec: f64) -> (Vec<f32>, Vec<f32>) {
        let total = self.left.len();
        if total == 0 {
            return (Vec::new(), Vec::new());
        }
        let sr = self.sample_rate as f64;
        let s = ((start_sec.max(0.0) * sr).round() as usize).min(total);
        let e = ((end_sec.max(start_sec) * sr).round() as usize).clamp(s, total);
        (self.left[s..e].to_vec(), self.right[s..e].to_vec())
    }

    pub fn waveform_peaks(&self, num_bins: usize) -> Vec<f32> {
        compute_waveform_peaks(&self.left, &self.right, num_bins)
    }
}

pub fn compute_waveform_peaks(left: &[f32], right: &[f32], num_bins: usize) -> Vec<f32> {
    let bins = num_bins.max(32);
    let n = left.len().min(right.len());
    if n == 0 {
        return vec![0.0; bins];
    }
    let mut peaks = vec![0.0f32; bins];
    for (i, peak) in peaks.iter_mut().enumerate() {
        let s = (i * n) / bins;
        let e = (((i + 1) * n) / bins).max(s + 1).min(n);
        let mut m = 0.0f32;
        let step = ((e - s) / 128).max(1);
        let mut j = s;
        while j < e {
            let v = 0.5 * (left[j].abs() + right[j].abs());
            if v > m {
                m = v;
            }
            j += step;
        }
        *peak = m.min(1.0);
    }
    peaks
}

fn resample_linear(input: &[f32], src_sr: u32, dst_sr: u32) -> Vec<f32> {
    if input.is_empty() || src_sr == dst_sr {
        return input.to_vec();
    }
    let ratio = dst_sr as f64 / src_sr as f64;
    let out_len = ((input.len() as f64) * ratio).round().max(1.0) as usize;
    let mut out = Vec::with_capacity(out_len);
    let inv = src_sr as f64 / dst_sr as f64;
    let last = input.len() - 1;
    for i in 0..out_len {
        let pos = i as f64 * inv;
        let idx = (pos.floor() as usize).min(last);
        let frac = (pos - idx as f64) as f32;
        let next = (idx + 1).min(last);
        out.push(input[idx] * (1.0 - frac) + input[next] * frac);
    }
    out
}

/// Low-pass anti-aliased 2:1 decimation from 44100 Hz stereo -> 22050 Hz mono for Basic Pitch.
pub fn stereo_44100_to_mono_22050(left: &[f32], right: &[f32]) -> Vec<f32> {
    let n = left.len().min(right.len());
    if n == 0 {
        return Vec::new();
    }
    let mut mono = Vec::with_capacity(n);
    for i in 0..n {
        mono.push(0.5 * (left[i] + right[i]));
    }
    // Clean 7-tap symmetric low-pass FIR kernel before 2:1 decimation
    const KERNEL: [f32; 7] = [-0.025, 0.0, 0.275, 0.50, 0.275, 0.0, -0.025];
    let out_len = n / 2;
    let mut out = Vec::with_capacity(out_len);
    for i in 0..out_len {
        let center = (i * 2) as isize;
        let mut acc = 0.0f32;
        for (k, &w) in KERNEL.iter().enumerate() {
            let idx = (center + k as isize - 3).clamp(0, (n - 1) as isize) as usize;
            acc += mono[idx] * w;
        }
        out.push(acc);
    }
    out
}

pub fn decode_audio_file(path: &Path) -> Result<DecodedAudio, String> {
    let file = File::open(path).map_err(|e| format!("无法打开音频文件: {e}"))?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());

    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(ext);
    }

    let probed = symphonia::default::get_probe()
        .format(
            &hint,
            mss,
            &FormatOptions::default(),
            &MetadataOptions::default(),
        )
        .map_err(|e| format!("不支持或损坏的音频格式: {e}"))?;

    let mut format = probed.format;
    let track = format
        .default_track()
        .ok_or_else(|| "音频文件中未找到有效音轨".to_string())?;
    let track_id = track.id;
    let src_sr = track.codec_params.sample_rate.unwrap_or(WORK_SAMPLE_RATE);

    let mut decoder = symphonia::default::get_codecs()
        .make(&track.codec_params, &DecoderOptions::default())
        .map_err(|e| format!("无法初始化音频解码器: {e}"))?;

    let mut raw_left: Vec<f32> = Vec::new();
    let mut raw_right: Vec<f32> = Vec::new();
    let mut sample_buf: Option<SampleBuffer<f32>> = None;

    loop {
        let packet = match format.next_packet() {
            Ok(p) => p,
            Err(SymphError::IoError(ref e))
                if e.kind() == std::io::ErrorKind::UnexpectedEof =>
            {
                break;
            }
            Err(SymphError::ResetRequired) => {
                decoder.reset();
                continue;
            }
            Err(_) => break,
        };

        if packet.track_id() != track_id {
            continue;
        }

        let decoded = match decoder.decode(&packet) {
            Ok(d) => d,
            Err(SymphError::DecodeError(_)) => continue,
            Err(_) => break,
        };

        let spec = *decoded.spec();
        let channels = spec.channels.count().max(1);
        let frames = decoded.frames();
        if frames == 0 {
            continue;
        }

        let buf = sample_buf.get_or_insert_with(|| {
            SampleBuffer::<f32>::new(decoded.capacity() as u64, spec)
        });
        if buf.capacity() < decoded.capacity() * channels {
            *buf = SampleBuffer::<f32>::new(decoded.capacity() as u64, spec);
        }
        buf.copy_interleaved_ref(decoded);
        let samples = buf.samples();

        raw_left.reserve(frames);
        raw_right.reserve(frames);
        if channels == 1 {
            for &s in samples {
                raw_left.push(s);
                raw_right.push(s);
            }
        } else {
            for frame in samples.chunks_exact(channels) {
                raw_left.push(frame[0]);
                raw_right.push(frame[1]);
            }
        }
    }

    if raw_left.is_empty() {
        return Err("音频文件解码后为空，请检查文件是否完整".into());
    }

    let left = resample_linear(&raw_left, src_sr, WORK_SAMPLE_RATE);
    let right = resample_linear(&raw_right, src_sr, WORK_SAMPLE_RATE);
    let duration_sec = left.len() as f64 / WORK_SAMPLE_RATE as f64;
    let name = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Audio")
        .to_string();

    Ok(DecodedAudio {
        name,
        path: path.to_string_lossy().to_string(),
        sample_rate: WORK_SAMPLE_RATE,
        left,
        right,
        duration_sec,
    })
}

/// Encode mono 44100 Hz float slice to 16-bit WAV bytes for instant UI preview (original or isolated vocals).
pub fn encode_mono_wav_44100(left: &[f32], right: &[f32]) -> Vec<u8> {
    let n = left.len().min(right.len());
    if n == 0 {
        return Vec::new();
    }
    let data_bytes = (n * 2) as u32;
    let mut wav = Vec::with_capacity(44 + data_bytes as usize);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data_bytes).to_le_bytes());
    wav.extend_from_slice(b"WAVE");
    wav.extend_from_slice(b"fmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&WORK_SAMPLE_RATE.to_le_bytes());
    wav.extend_from_slice(&(WORK_SAMPLE_RATE * 2).to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_bytes.to_le_bytes());

    let mut peak = 0.0f32;
    for i in 0..n {
        let v = (0.5 * (left[i] + right[i])).abs();
        if v > peak {
            peak = v;
        }
    }
    let scale = if peak > 0.95 { 0.95 / peak } else { 1.0 };

    for i in 0..n {
        let s = (0.5 * (left[i] + right[i]) * scale).clamp(-1.0, 1.0);
        let v = (s * 32767.0) as i16;
        wav.extend_from_slice(&v.to_le_bytes());
    }
    wav
}

/// Encode stereo 44100 Hz float slices to 16-bit WAV bytes for exporting isolated vocals.
pub fn encode_stereo_wav_44100(left: &[f32], right: &[f32]) -> Vec<u8> {
    let n = left.len().min(right.len());
    if n == 0 {
        return Vec::new();
    }
    let data_bytes = (n * 4) as u32;
    let mut wav = Vec::with_capacity(44 + data_bytes as usize);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data_bytes).to_le_bytes());
    wav.extend_from_slice(b"WAVE");
    wav.extend_from_slice(b"fmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&WORK_SAMPLE_RATE.to_le_bytes());
    wav.extend_from_slice(&(WORK_SAMPLE_RATE * 4).to_le_bytes());
    wav.extend_from_slice(&4u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_bytes.to_le_bytes());

    let mut peak = 0.0f32;
    for i in 0..n {
        peak = peak.max(left[i].abs()).max(right[i].abs());
    }
    let scale = if peak > 0.96 { 0.96 / peak } else { 1.0 };

    for i in 0..n {
        let lv = ((left[i] * scale).clamp(-1.0, 1.0) * 32767.0) as i16;
        let rv = ((right[i] * scale).clamp(-1.0, 1.0) * 32767.0) as i16;
        wav.extend_from_slice(&lv.to_le_bytes());
        wav.extend_from_slice(&rv.to_le_bytes());
    }
    wav
}
