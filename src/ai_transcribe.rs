//! Local AI Audio-to-MIDI engine powered by ONNX Runtime (`ort` dynamic loading):
//! - Piano / Instrumental MP3 -> MIDI via Spotify Basic Pitch (`basic_pitch_nmp.onnx`)
//! - Pop / Vocal Song MP3 -> Vocal Separation (`UVR-MDX-NET-Voc_FT.onnx`) -> Vocal Melody MIDI
//! - Automatic BPM estimation + Standard SMF `.mid` export (`midly`)

use std::collections::HashMap;
use std::f32::consts::PI;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use midly::num::{u15, u24, u28, u4, u7};
use midly::{Format, Header, MetaMessage, MidiMessage, Smf, Timing, Track, TrackEvent, TrackEventKind};
use ort::session::Session;
use ort::value::Tensor;
use rustfft::num_complex::Complex;
use rustfft::FftPlanner;
use serde::{Deserialize, Serialize};

use crate::audio_decode::{stereo_44100_to_mono_22050, DecodedAudio, BASIC_PITCH_SR, WORK_SAMPLE_RATE};
use crate::midi_engine::{MidiNote, MidiSong, TempoPoint, TimeSigPoint, TrackInfo};

// Basic Pitch constants (Spotify ICASSP 2022)
const BP_AUDIO_SAMPLES: usize = 43844;
const BP_FFT_HOP: usize = 256;
const BP_ANNOT_FRAMES: usize = 172;
const BP_OVERLAP_FRAMES: usize = 30;
const BP_OVERLAP_SAMPLES: usize = BP_OVERLAP_FRAMES * BP_FFT_HOP; // 7680
const BP_HOP_SAMPLES: usize = BP_AUDIO_SAMPLES - BP_OVERLAP_SAMPLES; // 36164
const BP_HALF_OVERLAP: usize = BP_OVERLAP_FRAMES / 2; // 15
const BP_MIDI_OFFSET: u8 = 21; // A0
const BP_NUM_PITCHES: usize = 88;
const BP_FPS: f64 = BASIC_PITCH_SR as f64 / BP_FFT_HOP as f64; // 86.1328125

// UVR-MDX-NET-Voc_FT.onnx constants
const MDX_N_FFT: usize = 7680;
const MDX_HOP: usize = 1024;
const MDX_DIM_F: usize = 3072;
const MDX_DIM_T: usize = 256;
const MDX_CHUNK_SAMPLES: usize = MDX_HOP * (MDX_DIM_T - 1); // 261120 (~5.92s)
const MDX_COMPENSATE: f32 = 1.021;

static ORT_INIT: OnceLock<Result<(), String>> = OnceLock::new();

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelStatus {
    pub ort_ready: bool,
    pub basic_pitch_ready: bool,
    pub vocal_mdx_ready: bool,
    pub models_dir: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TranscribeOptions {
    pub start_sec: f64,
    pub end_sec: f64,
    pub mode: String,             // "piano" | "vocal_melody"
    pub onset_threshold: f32,     // default 0.50 (piano) / 0.42 (vocal)
    pub frame_threshold: f32,     // default 0.30 (piano) / 0.28 (vocal)
    pub min_note_ms: f64,         // default 65.0 (piano) / 90.0 (vocal)
    pub override_bpm: Option<f64>,
}

impl Default for TranscribeOptions {
    fn default() -> Self {
        Self {
            start_sec: 0.0,
            end_sec: 30.0,
            mode: "piano".into(),
            onset_threshold: 0.48,
            frame_threshold: 0.30,
            min_note_ms: 70.0,
            override_bpm: None,
        }
    }
}

pub fn locate_file_candidates(rel_name: &str) -> Option<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(p) = exe.parent() {
            dirs.push(p.to_path_buf());
            if let Some(pp) = p.parent() {
                dirs.push(pp.to_path_buf());
                if let Some(ppp) = pp.parent() {
                    dirs.push(ppp.to_path_buf());
                }
            }
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        dirs.push(cwd);
    }

    for d in dirs {
        for sub in ["", "models", "dist", "..\\models", "..\\dist"] {
            let cand = if sub.is_empty() {
                d.join(rel_name)
            } else {
                d.join(sub).join(rel_name)
            };
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    None
}

pub fn check_model_status() -> ModelStatus {
    let ort_ready = locate_file_candidates("onnxruntime.dll").is_some();
    let bp = locate_file_candidates("basic_pitch_nmp.onnx");
    let mdx = locate_file_candidates("UVR-MDX-NET-Voc_FT.onnx");
    let models_dir = bp
        .as_ref()
        .and_then(|p| p.parent())
        .or_else(|| mdx.as_ref().and_then(|p| p.parent()))
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_else(|| "models".into());

    ModelStatus {
        ort_ready,
        basic_pitch_ready: bp.is_some(),
        vocal_mdx_ready: mdx.is_some(),
        models_dir,
    }
}

pub fn ensure_ort_initialized() -> Result<(), String> {
    ORT_INIT
        .get_or_init(|| {
            let dll = locate_file_candidates("onnxruntime.dll")
                .ok_or_else(|| "未找到 onnxruntime.dll，请确认它位于程序同目录或 dist/ 中".to_string())?;
            ort::init_from(dll.to_string_lossy().as_ref())
                .commit()
                .map_err(|e| format!("初始化 ONNX Runtime 失败: {e}"))?;
            Ok(())
        })
        .clone()
}

fn load_session(model_path: &Path) -> Result<Session, String> {
    ensure_ort_initialized()?;
    let threads = std::thread::available_parallelism()
        .map(|n| n.get().clamp(2, 8))
        .unwrap_or(4);
    Session::builder()
        .map_err(|e| format!("创建 ONNX SessionBuilder 失败: {e}"))?
        .with_intra_threads(threads)
        .map_err(|e| format!("设置线程数失败: {e}"))?
        .commit_from_file(model_path)
        .map_err(|e| format!("加载模型 {} 失败: {e}", model_path.display()))
}

// ======================================================================
// Stage 1: UVR-MDX-NET-Voc_FT Vocal Separation (Stereo 44.1 kHz STFT/iSTFT)
// ======================================================================
fn hann_window(n: usize) -> Vec<f32> {
    // Periodic Hann window matching PyTorch `torch.hann_window(n, periodic=True)`
    (0..n)
        .map(|i| 0.5 * (1.0 - (2.0 * PI * i as f32 / n as f32).cos()))
        .collect()
}

fn reflect_pad(sig: &[f32], pad: usize) -> Vec<f32> {
    let n = sig.len();
    let mut out = vec![0.0f32; n + 2 * pad];
    if n == 0 {
        return out;
    }
    for i in 0..pad {
        let src = (pad - i).min(n - 1);
        out[i] = sig[src];
    }
    out[pad..pad + n].copy_from_slice(sig);
    for i in 0..pad {
        let src = n.saturating_sub(2 + i);
        out[pad + n + i] = sig[src];
    }
    out
}

fn stft_single_chunk(
    left: &[f32],
    right: &[f32],
    window: &[f32],
    fft: &dyn rustfft::Fft<f32>,
) -> Vec<f32> {
    let pad = MDX_N_FFT / 2;
    let l_pad = reflect_pad(left, pad);
    let r_pad = reflect_pad(right, pad);

    // Output tensor layout: [1, 4, MDX_DIM_F, MDX_DIM_T]
    let plane = MDX_DIM_F * MDX_DIM_T;
    let mut spec = vec![0.0f32; 4 * plane];
    let mut buf = vec![Complex::new(0.0f32, 0.0f32); MDX_N_FFT];

    for (padded, ch_idx) in [(&l_pad, 0usize), (&r_pad, 2usize)] {
        let re_base = ch_idx * plane;
        let im_base = (ch_idx + 1) * plane;
        for t in 0..MDX_DIM_T {
            let start = t * MDX_HOP;
            for i in 0..MDX_N_FFT {
                let s = if start + i < padded.len() {
                    padded[start + i]
                } else {
                    0.0
                };
                buf[i] = Complex::new(s * window[i], 0.0);
            }
            fft.process(&mut buf);
            for f in 0..MDX_DIM_F {
                let idx = f * MDX_DIM_T + t;
                spec[re_base + idx] = buf[f].re;
                spec[im_base + idx] = buf[f].im;
            }
        }
    }
    spec
}

fn istft_single_chunk(
    spec: &[f32],
    out_len: usize,
    window: &[f32],
    ifft: &dyn rustfft::Fft<f32>,
) -> (Vec<f32>, Vec<f32>) {
    let pad = MDX_N_FFT / 2;
    let full_len = out_len + 2 * pad;
    let plane = MDX_DIM_F * MDX_DIM_T;
    let inv_n = 1.0f32 / MDX_N_FFT as f32;

    let mut out_l = vec![0.0f32; full_len];
    let mut out_r = vec![0.0f32; full_len];
    let mut norm = vec![0.0f32; full_len];
    let mut buf = vec![Complex::new(0.0f32, 0.0f32); MDX_N_FFT];

    for t in 0..MDX_DIM_T {
        let start = t * MDX_HOP;
        for i in 0..MDX_N_FFT {
            if start + i < full_len {
                norm[start + i] += window[i] * window[i];
            }
        }
    }

    for (ch_base, target) in [(0usize, &mut out_l), (2usize, &mut out_r)] {
        let re_base = ch_base * plane;
        let im_base = (ch_base + 1) * plane;
        for t in 0..MDX_DIM_T {
            for b in buf.iter_mut() {
                *b = Complex::new(0.0, 0.0);
            }
            for f in 0..MDX_DIM_F {
                let idx = f * MDX_DIM_T + t;
                let c = Complex::new(spec[re_base + idx], spec[im_base + idx]);
                buf[f] = c;
                if f > 0 && f < MDX_N_FFT / 2 {
                    buf[MDX_N_FFT - f] = c.conj();
                }
            }
            ifft.process(&mut buf);
            let start = t * MDX_HOP;
            for i in 0..MDX_N_FFT {
                if start + i < full_len {
                    target[start + i] += buf[i].re * inv_n * window[i];
                }
            }
        }
    }

    let mut res_l = vec![0.0f32; out_len];
    let mut res_r = vec![0.0f32; out_len];
    for i in 0..out_len {
        let denom = norm[pad + i].max(1e-6);
        res_l[i] = (out_l[pad + i] / denom) * MDX_COMPENSATE;
        res_r[i] = (out_r[pad + i] / denom) * MDX_COMPENSATE;
    }
    (res_l, res_r)
}

/// Isolate stereo vocals from a 44.1 kHz stereo clip using `UVR-MDX-NET-Voc_FT.onnx`.
pub fn separate_vocals_mdx<F>(
    left: &[f32],
    right: &[f32],
    on_progress: F,
) -> Result<(Vec<f32>, Vec<f32>), String>
where
    F: FnMut(f32, &str),
{
    separate_vocals_mdx_range(left, right, 0.04, 0.64, on_progress)
}

pub fn separate_vocals_mdx_range<F>(
    left: &[f32],
    right: &[f32],
    progress_start: f32,
    progress_end: f32,
    mut on_progress: F,
) -> Result<(Vec<f32>, Vec<f32>), String>
where
    F: FnMut(f32, &str),
{
    let n = left.len().min(right.len());
    if n == 0 {
        return Ok((Vec::new(), Vec::new()));
    }

    let model_path = locate_file_candidates("UVR-MDX-NET-Voc_FT.onnx")
        .ok_or_else(|| "未找到人声分离模型 UVR-MDX-NET-Voc_FT.onnx（应位于 models/ 目录）".to_string())?;
    on_progress(progress_start, "正在加载人声分离模型 (UVR MDX-Net)...");
    let mut session = load_session(&model_path)?;
    let input_name = session.inputs[0].name.clone();
    let output_name = session.outputs[0].name.clone();

    let mut planner = FftPlanner::<f32>::new();
    let fft = planner.plan_fft_forward(MDX_N_FFT);
    let ifft = planner.plan_fft_inverse(MDX_N_FFT);
    let window = hann_window(MDX_N_FFT);

    // Overlap-trim chunking: 0.75s margin on each side eliminates boundary artifacts cleanly
    let margin = (WORK_SAMPLE_RATE as usize * 3) / 4; // 33075 samples
    let usable_step = MDX_CHUNK_SAMPLES.saturating_sub(2 * margin).max(MDX_HOP * 64);

    // Pad total audio with leading/trailing `margin` zeros
    let mut pad_l = vec![0.0f32; margin + n + margin + MDX_CHUNK_SAMPLES];
    let mut pad_r = vec![0.0f32; margin + n + margin + MDX_CHUNK_SAMPLES];
    pad_l[margin..margin + n].copy_from_slice(&left[..n]);
    pad_r[margin..margin + n].copy_from_slice(&right[..n]);

    let total_chunks = ((n + usable_step - 1) / usable_step).max(1);
    let mut out_l = vec![0.0f32; n];
    let mut out_r = vec![0.0f32; n];

    let loop_start = progress_start + (progress_end - progress_start) * 0.08;
    let loop_span = (progress_end - loop_start).max(0.01);

    for c in 0..total_chunks {
        let pct = loop_start + loop_span * (c as f32 / total_chunks as f32);
        on_progress(
            pct,
            &format!("AI 正在分离人声 ({}/{})...", c + 1, total_chunks),
        );

        let src_start = c * usable_step;
        let chunk_l = &pad_l[src_start..src_start + MDX_CHUNK_SAMPLES];
        let chunk_r = &pad_r[src_start..src_start + MDX_CHUNK_SAMPLES];

        let spec_in = stft_single_chunk(chunk_l, chunk_r, &window, fft.as_ref());
        let tensor_in = Tensor::from_array(([1usize, 4, MDX_DIM_F, MDX_DIM_T], spec_in))
            .map_err(|e| format!("构造 MDX 输入张量失败: {e}"))?;

        let outputs = session
            .run(ort::inputs![input_name.as_str() => tensor_in])
            .map_err(|e| format!("人声分离推理失败: {e}"))?;

        let (_shape, spec_out) = outputs[output_name.as_str()]
            .try_extract_tensor::<f32>()
            .map_err(|e| format!("读取 MDX 输出张量失败: {e}"))?;

        let (voc_l, voc_r) = istft_single_chunk(spec_out, MDX_CHUNK_SAMPLES, &window, ifft.as_ref());

        let dst_start = c * usable_step;
        let copy_len = usable_step.min(n.saturating_sub(dst_start));
        out_l[dst_start..dst_start + copy_len].copy_from_slice(&voc_l[margin..margin + copy_len]);
        out_r[dst_start..dst_start + copy_len].copy_from_slice(&voc_r[margin..margin + copy_len]);
    }

    on_progress(progress_end, "人声分离完成");
    Ok((out_l, out_r))
}

/// Standalone Stage-1 vocal separation on a selected clip range so users can preview before transcribing.
pub fn separate_audio_clip_vocals<F>(
    audio: &DecodedAudio,
    start_sec: f64,
    end_sec: f64,
    mut on_progress: F,
) -> Result<(Vec<f32>, Vec<f32>, f64, f64), String>
where
    F: FnMut(f32, &str),
{
    let s = start_sec.max(0.0).min(audio.duration_sec);
    let e = end_sec.max(s + 0.5).min(audio.duration_sec);
    let (clip_l, clip_r) = audio.slice_range(s, e);
    if clip_l.len() < WORK_SAMPLE_RATE as usize / 2 {
        return Err("选中的音频片段过短（至少需要 0.5 秒）".into());
    }
    let (vl, vr) = separate_vocals_mdx_range(&clip_l, &clip_r, 0.04, 0.98, |p, msg| {
        on_progress(p, msg);
    })?;
    on_progress(1.0, "人声分离完成，可直接试听对比！");
    Ok((vl, vr, s, e))
}

// ======================================================================
// Stage 2: Spotify Basic Pitch ONNX Inference + Note & Melody Decoding
// ======================================================================
fn run_basic_pitch_matrices<F>(
    mono_22050: &[f32],
    progress_start: f32,
    progress_end: f32,
    mut on_progress: F,
) -> Result<(Vec<[f32; BP_NUM_PITCHES]>, Vec<[f32; BP_NUM_PITCHES]>), String>
where
    F: FnMut(f32, &str),
{
    if mono_22050.is_empty() {
        return Ok((Vec::new(), Vec::new()));
    }
    let model_path = locate_file_candidates("basic_pitch_nmp.onnx")
        .ok_or_else(|| "未找到音符识别模型 basic_pitch_nmp.onnx（应位于 models/ 目录）".to_string())?;
    on_progress(progress_start, "正在加载 Basic Pitch 音符识别模型...");
    let mut session = load_session(&model_path)?;
    let input_name = session.inputs[0].name.clone();

    // Identify note & onset output indices reliably by inspecting output shapes/names.
    // In Spotify's official nmp.onnx (tf2onnx):
    //   output 0: StatefulPartitionedCall:0 -> [1, 172, 264] (contour)
    //   output 1: StatefulPartitionedCall:1 -> [1, 172, 88]  (note)
    //   output 2: StatefulPartitionedCall:2 -> [1, 172, 88]  (onset)
    let mut note_out_name: Option<String> = None;
    let mut onset_out_name: Option<String> = None;
    let mut out_88_names: Vec<String> = Vec::new();
    for out in &session.outputs {
        let low = out.name.to_ascii_lowercase();
        if low.contains("note") {
            note_out_name = Some(out.name.clone());
        } else if low.contains("onset") {
            onset_out_name = Some(out.name.clone());
        }
        if let Some(shape) = out.output_type.tensor_shape() {
            if shape.last().copied() == Some(88) {
                out_88_names.push(out.name.clone());
            }
        }
    }
    if note_out_name.is_none() || onset_out_name.is_none() {
        // Fallback for tf2onnx StatefulPartitionedCall:1 (note) & :2 (onset)
        if out_88_names.len() >= 2 {
            out_88_names.sort();
            note_out_name = Some(out_88_names[0].clone());
            onset_out_name = Some(out_88_names[1].clone());
        } else if session.outputs.len() >= 3 {
            note_out_name = Some(session.outputs[1].name.clone());
            onset_out_name = Some(session.outputs[2].name.clone());
        } else {
            return Err("Basic Pitch ONNX 输出结构不匹配".into());
        }
    }
    let note_key = note_out_name.unwrap();
    let onset_key = onset_out_name.unwrap();

    // Normalize input gently so quiet clips trigger Basic Pitch reliably
    let peak = mono_22050.iter().fold(0.0f32, |m, &x| m.max(x.abs()));
    let norm_gain = if peak > 1e-4 && peak < 0.7 {
        (0.85 / peak).min(6.0)
    } else if peak > 1.0 {
        0.95 / peak
    } else {
        1.0
    };

    // Prepend half-overlap zeros exactly like Spotify Basic Pitch's `window_audio_file`
    let lead_pad = BP_OVERLAP_SAMPLES / 2;
    let mut padded = Vec::with_capacity(lead_pad + mono_22050.len() + BP_AUDIO_SAMPLES);
    padded.resize(lead_pad, 0.0f32);
    padded.extend(mono_22050.iter().map(|&s| s * norm_gain));

    let num_windows = ((mono_22050.len() + BP_HOP_SAMPLES - 1) / BP_HOP_SAMPLES).max(1);
    let mut all_notes: Vec<[f32; BP_NUM_PITCHES]> = Vec::new();
    let mut all_onsets: Vec<[f32; BP_NUM_PITCHES]> = Vec::new();

    for w in 0..num_windows {
        let pct = progress_start + (progress_end - progress_start) * (w as f32 / num_windows as f32);
        on_progress(pct, &format!("AI 正在识别音符 ({}/{})...", w + 1, num_windows));

        let start = w * BP_HOP_SAMPLES;
        let mut window_buf = vec![0.0f32; BP_AUDIO_SAMPLES];
        if start < padded.len() {
            let copy_n = (padded.len() - start).min(BP_AUDIO_SAMPLES);
            window_buf[..copy_n].copy_from_slice(&padded[start..start + copy_n]);
        }

        let tensor_in = Tensor::from_array(([1usize, BP_AUDIO_SAMPLES, 1], window_buf))
            .map_err(|e| format!("构造 Basic Pitch 输入张量失败: {e}"))?;
        let outputs = session
            .run(ort::inputs![input_name.as_str() => tensor_in])
            .map_err(|e| format!("Basic Pitch 推理失败: {e}"))?;

        let (_, note_flat) = outputs[note_key.as_str()]
            .try_extract_tensor::<f32>()
            .map_err(|e| format!("读取 note 张量失败: {e}"))?;
        let (_, onset_flat) = outputs[onset_key.as_str()]
            .try_extract_tensor::<f32>()
            .map_err(|e| format!("读取 onset 张量失败: {e}"))?;

        // Trim half-overlap frames on each side (Spotify `unwrap_output`)
        let f_start = BP_HALF_OVERLAP;
        let f_end = BP_ANNOT_FRAMES - BP_HALF_OVERLAP;
        for f in f_start..f_end {
            let base = f * BP_NUM_PITCHES;
            if base + BP_NUM_PITCHES > note_flat.len() || base + BP_NUM_PITCHES > onset_flat.len() {
                break;
            }
            let mut n_row = [0.0f32; BP_NUM_PITCHES];
            let mut o_row = [0.0f32; BP_NUM_PITCHES];
            n_row.copy_from_slice(&note_flat[base..base + BP_NUM_PITCHES]);
            o_row.copy_from_slice(&onset_flat[base..base + BP_NUM_PITCHES]);
            all_notes.push(n_row);
            all_onsets.push(o_row);
        }
    }

    let expected_frames = ((mono_22050.len() as f64 / BP_FFT_HOP as f64).ceil() as usize).max(1);
    all_notes.truncate(expected_frames);
    all_onsets.truncate(expected_frames);

    Ok((all_notes, all_onsets))
}

#[derive(Debug, Clone)]
struct RawDetectedNote {
    start_sec: f64,
    end_sec: f64,
    pitch: u8,
    amplitude: f32,
}

fn decode_basic_pitch_notes(
    notes: &[[f32; BP_NUM_PITCHES]],
    onsets: &[[f32; BP_NUM_PITCHES]],
    onset_thresh: f32,
    frame_thresh: f32,
    min_note_sec: f64,
    vocal_mode: bool,
) -> Vec<RawDetectedNote> {
    let n_frames = notes.len();
    if n_frames < 3 {
        return Vec::new();
    }

    let mut remaining = notes.to_vec();
    let energy_tol: usize = if vocal_mode { 10 } else { 11 };
    let min_frames = ((min_note_sec * BP_FPS).round() as usize).max(2);

    let mut detected: Vec<RawDetectedNote> = Vec::new();

    // 1. Collect onset peaks in reverse time order (matching Spotify Basic Pitch decoding)
    let mut onset_peaks: Vec<(usize, usize)> = Vec::new();
    for t in 1..(n_frames - 1) {
        for p in 0..BP_NUM_PITCHES {
            let v = onsets[t][p];
            if v >= onset_thresh && v >= onsets[t - 1][p] && v > onsets[t + 1][p] {
                onset_peaks.push((t, p));
            }
        }
    }
    onset_peaks.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));

    for (t_start, p) in onset_peaks {
        let mut t = t_start;
        let mut since_energy = 0usize;
        let mut max_amp = remaining[t][p].max(onsets[t][p]);
        while t + 1 < n_frames && since_energy < energy_tol {
            t += 1;
            let e = remaining[t][p];
            if e > max_amp {
                max_amp = e;
            }
            if e < frame_thresh {
                since_energy += 1;
            } else {
                since_energy = 0;
            }
        }
        let t_end = t.saturating_sub(since_energy).max(t_start + 1);
        if t_end - t_start >= min_frames {
            for k in t_start..=t_end.min(n_frames - 1) {
                remaining[k][p] = 0.0;
                if p > 0 {
                    remaining[k][p - 1] *= 0.25;
                }
                if p + 1 < BP_NUM_PITCHES {
                    remaining[k][p + 1] *= 0.25;
                }
            }
            detected.push(RawDetectedNote {
                start_sec: t_start as f64 / BP_FPS,
                end_sec: t_end as f64 / BP_FPS,
                pitch: BP_MIDI_OFFSET + p as u8,
                amplitude: max_amp.clamp(0.1, 1.0),
            });
        }
    }

    // 2. Also pick sustained/legato notes from remaining frame activations (especially helpful for vocals!)
    let high_frame_thresh = (frame_thresh + 0.16).min(0.85);
    loop {
        let mut best_val = 0.0f32;
        let mut best_t = 0usize;
        let mut best_p = 0usize;
        for (t, row) in remaining.iter().enumerate() {
            for (p, &v) in row.iter().enumerate() {
                if v > best_val {
                    best_val = v;
                    best_t = t;
                    best_p = p;
                }
            }
        }
        if best_val < high_frame_thresh {
            break;
        }
        // Expand backward and forward
        let mut t0 = best_t;
        let mut gap = 0usize;
        while t0 > 0 && gap < energy_tol / 2 {
            t0 -= 1;
            if remaining[t0][best_p] < frame_thresh {
                gap += 1;
            } else {
                gap = 0;
            }
        }
        t0 = (t0 + gap).min(best_t);

        let mut t1 = best_t;
        gap = 0;
        while t1 + 1 < n_frames && gap < energy_tol {
            t1 += 1;
            if remaining[t1][best_p] < frame_thresh {
                gap += 1;
            } else {
                gap = 0;
            }
        }
        t1 = t1.saturating_sub(gap).max(best_t + 1);

        for k in t0..=t1.min(n_frames - 1) {
            remaining[k][best_p] = 0.0;
        }
        if t1 - t0 >= min_frames {
            detected.push(RawDetectedNote {
                start_sec: t0 as f64 / BP_FPS,
                end_sec: t1 as f64 / BP_FPS,
                pitch: BP_MIDI_OFFSET + best_p as u8,
                amplitude: best_val.clamp(0.1, 1.0),
            });
        }
    }

    detected.sort_by(|a, b| {
        a.start_sec
            .partial_cmp(&b.start_sec)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(b.amplitude.partial_cmp(&a.amplitude).unwrap_or(std::cmp::Ordering::Equal))
    });

    if vocal_mode {
        clean_vocal_melody_notes(detected, min_note_sec)
    } else {
        detected
    }
}

/// Clean monophonic vocal melody: suppress octave/harmonic ghosts, merge vibrato splits, drop short blips.
fn clean_vocal_melody_notes(
    mut notes: Vec<RawDetectedNote>,
    min_note_sec: f64,
) -> Vec<RawDetectedNote> {
    if notes.is_empty() {
        return notes;
    }

    // Filter out implausible sub-bass / ultra-high whistling noise outside vocal singing range (C2..C7)
    notes.retain(|n| (36..=96).contains(&n.pitch));

    // Monophonic suppression: when two notes start within 60ms, keep the stronger fundamental
    let mut mono: Vec<RawDetectedNote> = Vec::new();
    for n in notes {
        if let Some(last) = mono.last_mut() {
            if (n.start_sec - last.start_sec).abs() <= 0.06 {
                // Keep louder; if nearly tied, prefer non-octave lower fundamental
                if n.amplitude > last.amplitude + 0.08 {
                    *last = n;
                }
                continue;
            }
            // Merge adjacent same-pitch notes split by brief vibrato dip (< 65ms gap)
            if n.pitch == last.pitch && n.start_sec <= last.end_sec + 0.065 {
                last.end_sec = last.end_sec.max(n.end_sec);
                last.amplitude = last.amplitude.max(n.amplitude);
                continue;
            }
            // Trim overlap cleanly so melody stays monophonic
            if last.end_sec > n.start_sec {
                last.end_sec = n.start_sec.max(last.start_sec + 0.04);
            }
        }
        mono.push(n);
    }

    // Remove residual ultra-short vibrato/breath fragments
    mono.retain(|n| (n.end_sec - n.start_sec) >= min_note_sec * 0.85);
    mono
}

/// Estimate musical BPM (65..175) from note onset inter-onset intervals (IOI histogram).
fn estimate_bpm_from_notes(notes: &[RawDetectedNote]) -> f64 {
    if notes.len() < 4 {
        return 120.0;
    }

    // Deduplicate simultaneous chord onsets within 35ms
    let mut onsets: Vec<f64> = Vec::new();
    for n in notes {
        if onsets.last().map_or(true, |&prev| n.start_sec - prev > 0.035) {
            onsets.push(n.start_sec);
        }
    }
    if onsets.len() < 4 {
        return 120.0;
    }

    // Vote across candidate integer BPMs (65..=175) using IOI alignment to beat & half-beat grid
    let mut best_bpm = 120.0f64;
    let mut best_score = f64::NEG_INFINITY;

    for bpm_i in 65..=175 {
        let bpm = bpm_i as f64;
        let beat_sec = 60.0 / bpm;
        let mut score = 0.0f64;

        for i in 0..onsets.len() {
            let max_j = (i + 4).min(onsets.len());
            for j in (i + 1)..max_j {
                let dt = onsets[j] - onsets[i];
                if dt < 0.14 || dt > 2.4 {
                    continue;
                }
                let beats = dt / beat_sec;
                // Check fit against 0.5, 1.0, 1.5, 2.0, 3.0, 4.0 beats
                let nearest_half = (beats * 2.0).round() / 2.0;
                if nearest_half < 0.5 || nearest_half > 4.0 {
                    continue;
                }
                let err = (beats - nearest_half).abs();
                if err < 0.12 {
                    let is_whole = (nearest_half - nearest_half.round()).abs() < 1e-6;
                    let w = if is_whole { 1.35 } else { 0.85 };
                    score += w * (1.0 - err / 0.12);
                }
            }
        }
        // Gentle prior favoring common pop/piano tempo range (85..142 BPM) to prevent half/double-time drift
        let center_prior = -0.0025 * (bpm - 115.0).abs();
        score += center_prior * (onsets.len() as f64).min(40.0);

        if score > best_score {
            best_score = score;
            best_bpm = bpm;
        }
    }

    best_bpm
}

/// Full end-to-end audio clip -> MidiSong transcription (+ optional isolated vocal clip return).
#[allow(dead_code)]
pub fn transcribe_audio_clip<F>(
    audio: &DecodedAudio,
    opts: &TranscribeOptions,
    on_progress: F,
) -> Result<(MidiSong, Option<(Vec<f32>, Vec<f32>)>), String>
where
    F: FnMut(f32, &str),
{
    transcribe_audio_clip_with_cache(audio, opts, None, on_progress)
}

/// Audio clip -> MidiSong transcription, optionally reusing already-separated vocals to skip UVR.
pub fn transcribe_audio_clip_with_cache<F>(
    audio: &DecodedAudio,
    opts: &TranscribeOptions,
    cached_vocals: Option<(Vec<f32>, Vec<f32>)>,
    mut on_progress: F,
) -> Result<(MidiSong, Option<(Vec<f32>, Vec<f32>)>), String>
where
    F: FnMut(f32, &str),
{
    let start_sec = opts.start_sec.max(0.0).min(audio.duration_sec);
    let end_sec = opts.end_sec.max(start_sec + 0.5).min(audio.duration_sec);
    let (clip_l, clip_r) = audio.slice_range(start_sec, end_sec);
    if clip_l.len() < WORK_SAMPLE_RATE as usize / 2 {
        return Err("选中的音频片段过短（至少需要 0.5 秒）".into());
    }

    let vocal_mode = opts.mode == "vocal_melody";
    let (target_l, target_r, separated_vocals, reused_cache) = if vocal_mode {
        if let Some((vl, vr)) = cached_vocals {
            on_progress(0.08, "复用已分离人声，跳过分离直接识别旋律...");
            (vl.clone(), vr.clone(), Some((vl, vr)), true)
        } else {
            let (vl, vr) = separate_vocals_mdx(&clip_l, &clip_r, |p, msg| on_progress(p, msg))?;
            (vl.clone(), vr.clone(), Some((vl, vr)), false)
        }
    } else {
        on_progress(0.08, "正在重采样音频至 22.05 kHz...");
        (clip_l, clip_r, None, false)
    };

    let mono_22k = stereo_44100_to_mono_22050(&target_l, &target_r);
    let p_start = if vocal_mode && !reused_cache { 0.66 } else { 0.15 };
    let (note_mat, onset_mat) =
        run_basic_pitch_matrices(&mono_22k, p_start, 0.92, |p, msg| on_progress(p, msg))?;

    on_progress(0.94, "正在解码音符与估算曲速 BPM...");
    let raw_notes = decode_basic_pitch_notes(
        &note_mat,
        &onset_mat,
        opts.onset_threshold.clamp(0.15, 0.90),
        opts.frame_threshold.clamp(0.10, 0.85),
        (opts.min_note_ms / 1000.0).clamp(0.03, 0.40),
        vocal_mode,
    );

    if raw_notes.is_empty() {
        return Err("未识别出有效音符，请尝试调低「起音阈值」或选择声音更清晰的片段".into());
    }

    let bpm = opts
        .override_bpm
        .filter(|&b| (30.0..=240.0).contains(&b))
        .unwrap_or_else(|| estimate_bpm_from_notes(&raw_notes));

    let tpb: u32 = 480;
    let sec_per_beat = 60.0 / bpm;
    let tempo_us = (60_000_000.0 / bpm).round() as u32;

    let mut midi_notes: Vec<MidiNote> = raw_notes
        .iter()
        .map(|rn| {
            let st_beat = rn.start_sec / sec_per_beat;
            let en_beat = rn.end_sec.max(rn.start_sec + 0.04) / sec_per_beat;
            let vel = ((48.0 + rn.amplitude * 74.0).round() as i32).clamp(40, 122) as u8;
            MidiNote {
                start_tick: (st_beat * tpb as f64).round() as u64,
                end_tick: (en_beat * tpb as f64).round().max(1.0) as u64,
                start_sec: rn.start_sec,
                end_sec: rn.end_sec.max(rn.start_sec + 0.04),
                start_beat: st_beat,
                end_beat: en_beat,
                pitch: rn.pitch,
                velocity: vel,
                channel: 0,
                track_index: 0,
            }
        })
        .collect();

    midi_notes.sort_by(|a, b| a.start_tick.cmp(&b.start_tick).then(b.pitch.cmp(&a.pitch)));

    let min_p = midi_notes.iter().map(|n| n.pitch).min().unwrap_or(60);
    let max_p = midi_notes.iter().map(|n| n.pitch).max().unwrap_or(72);
    let track_name = if vocal_mode {
        "AI Vocal Melody".to_string()
    } else {
        "AI Piano Transcription".to_string()
    };
    let duration_sec = midi_notes
        .iter()
        .map(|n| n.end_sec)
        .fold(0.5f64, f64::max);
    let total_beats = midi_notes
        .iter()
        .map(|n| n.end_beat)
        .fold(1.0f64, f64::max);

    let suffix = if vocal_mode { "AI人声主旋律" } else { "AI钢琴转写" };
    let mut song = MidiSong {
        name: format!("{}_{}", audio.name, suffix),
        path: None,
        ticks_per_beat: tpb,
        duration_sec,
        total_beats,
        total_bars: 1.0,
        primary_bpm: bpm,
        tracks: vec![TrackInfo {
            index: 0,
            name: track_name.clone(),
            note_count: midi_notes.len(),
            is_percussion: false,
            min_pitch: min_p,
            max_pitch: max_p,
            label: format!("音轨 1: {} ({} 音)", track_name, midi_notes.len()),
        }],
        notes: midi_notes,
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

    on_progress(1.0, "转换完成！");
    Ok((song, separated_vocals))
}

// ======================================================================
// Standard SMF `.mid` File Exporter
// ======================================================================
pub fn export_song_to_midi_bytes(song: &MidiSong) -> Result<Vec<u8>, String> {
    let tpb = song.ticks_per_beat.clamp(24, 9600) as u16;
    let header = Header::new(Format::Parallel, Timing::Metrical(u15::new(tpb)));

    let mut track0: Track = Vec::new();
    let tempo_us = song
        .tempo_map
        .first()
        .map(|t| t.tempo_us)
        .unwrap_or_else(|| (60_000_000.0 / song.primary_bpm.max(20.0)).round() as u32);

    track0.push(TrackEvent {
        delta: u28::new(0),
        kind: TrackEventKind::Meta(MetaMessage::Tempo(u24::new(tempo_us.min(0xFF_FFFF)))),
    });
    track0.push(TrackEvent {
        delta: u28::new(0),
        kind: TrackEventKind::Meta(MetaMessage::TimeSignature(4, 2, 24, 8)),
    });

    // Group notes by track_index
    let mut by_track: HashMap<usize, Vec<&MidiNote>> = HashMap::new();
    for n in &song.notes {
        by_track.entry(n.track_index).or_default().push(n);
    }

    let mut tracks: Vec<Track> = Vec::new();
    let mut track_keys: Vec<usize> = by_track.keys().copied().collect();
    track_keys.sort_unstable();
    let track_name_bufs: Vec<Vec<u8>> = track_keys
        .iter()
        .map(|&t_key| {
            song.tracks
                .iter()
                .find(|t| t.index == t_key)
                .map(|t| t.name.chars().filter(|c| c.is_ascii()).collect::<String>())
                .unwrap_or_default()
                .into_bytes()
        })
        .collect();

    if track_keys.is_empty() {
        track0.push(TrackEvent {
            delta: u28::new(0),
            kind: TrackEventKind::Meta(MetaMessage::EndOfTrack),
        });
        tracks.push(track0);
    } else {
        for (i, t_key) in track_keys.into_iter().enumerate() {
            let mut trk: Track = if i == 0 {
                std::mem::take(&mut track0)
            } else {
                Vec::new()
            };

            if !track_name_bufs[i].is_empty() {
                trk.push(TrackEvent {
                    delta: u28::new(0),
                    kind: TrackEventKind::Meta(MetaMessage::TrackName(&track_name_bufs[i])),
                });
            }

            let mut events: Vec<(u64, u8, u8, u8, bool)> = Vec::new();
            for n in &by_track[&t_key] {
                events.push((n.start_tick, n.channel.min(15), n.pitch.min(127), n.velocity.clamp(1, 127), true));
                events.push((n.end_tick.max(n.start_tick + 1), n.channel.min(15), n.pitch.min(127), 0, false));
            }
            // NoteOff before NoteOn on same tick
            events.sort_by(|a, b| a.0.cmp(&b.0).then(a.4.cmp(&b.4)).then(a.2.cmp(&b.2)));

            let mut prev_tick = 0u64;
            for (tick, ch, pitch, vel, is_on) in events {
                let delta = tick.saturating_sub(prev_tick).min(0x0FFF_FFFF) as u32;
                prev_tick = tick;
                let msg = if is_on {
                    MidiMessage::NoteOn {
                        key: u7::new(pitch),
                        vel: u7::new(vel),
                    }
                } else {
                    MidiMessage::NoteOff {
                        key: u7::new(pitch),
                        vel: u7::new(0),
                    }
                };
                trk.push(TrackEvent {
                    delta: u28::new(delta),
                    kind: TrackEventKind::Midi {
                        channel: u4::new(ch),
                        message: msg,
                    },
                });
            }
            trk.push(TrackEvent {
                delta: u28::new(0),
                kind: TrackEventKind::Meta(MetaMessage::EndOfTrack),
            });
            tracks.push(trk);
        }
    }

    let smf = Smf { header, tracks };
    let mut out = Vec::new();
    smf.write_std(&mut out)
        .map_err(|e| format!("写入标准 MIDI 数据失败: {e}"))?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::midi_engine::{build_sample_song, parse_midi_bytes};

    #[test]
    fn test_export_and_reparse_midi() {
        let song = build_sample_song("ode");
        let bytes = export_song_to_midi_bytes(&song).expect("export midi");
        assert!(bytes.starts_with(b"MThd"));
        let reparsed = parse_midi_bytes(&bytes, "test".into(), None).expect("reparse midi");
        assert_eq!(reparsed.notes.len(), song.notes.len());
        assert!((reparsed.primary_bpm - song.primary_bpm).abs() < 0.5);
    }

    #[test]
    fn test_onnx_basic_pitch_end_to_end_on_synth_piano() {
        let status = check_model_status();
        assert!(status.ort_ready, "onnxruntime.dll should be present");
        assert!(status.basic_pitch_ready, "basic_pitch_nmp.onnx should be present");
        assert!(status.vocal_mdx_ready, "UVR-MDX-NET-Voc_FT.onnx should be present");

        // Synthesize a clean 4-note C-major piano melody (C4, E4, G4, C5) at 44.1 kHz
        let sr = WORK_SAMPLE_RATE as usize;
        let total = sr * 3;
        let mut sig = vec![0.0f32; total];
        let notes_spec = [(60u8, 0.2f32, 0.5f32), (64, 0.8, 0.5), (67, 1.4, 0.5), (72, 2.0, 0.6)];
        for (midi, t0, dur) in notes_spec {
            let freq = 440.0 * 2.0f32.powf((midi as f32 - 69.0) / 12.0);
            let s0 = (t0 * sr as f32) as usize;
            let len = (dur * sr as f32) as usize;
            for i in 0..len {
                if s0 + i >= total { break; }
                let t = i as f32 / sr as f32;
                let w = (2.0 * PI * freq * t).sin()
                    + 0.3 * (4.0 * PI * freq * t).sin() * (-4.0 * t).exp();
                let env = (-2.5 * t).exp() * (t / 0.01).min(1.0);
                sig[s0 + i] += w * env * 0.5;
            }
        }
        let audio = DecodedAudio {
            name: "synth_test".into(),
            path: String::new(),
            sample_rate: WORK_SAMPLE_RATE,
            left: sig.clone(),
            right: sig,
            duration_sec: 3.0,
        };
        let opts = TranscribeOptions {
            start_sec: 0.0,
            end_sec: 3.0,
            mode: "piano".into(),
            onset_threshold: 0.45,
            frame_threshold: 0.28,
            min_note_ms: 60.0,
            override_bpm: None,
        };
        let (song, _) = transcribe_audio_clip(&audio, &opts, |_, _| {}).expect("basic pitch transcribe");
        let pitches: Vec<u8> = song.notes.iter().map(|n| n.pitch).collect();
        println!("BASIC_PITCH_DETECTED_PITCHES: {:?} (BPM: {})", pitches, song.primary_bpm);
        assert!(pitches.contains(&60), "Expected C4 (60) in {:?}", pitches);
        assert!(pitches.contains(&64), "Expected E4 (64) in {:?}", pitches);
        assert!(pitches.contains(&67), "Expected G4 (67) in {:?}", pitches);
        assert!(pitches.contains(&72), "Expected C5 (72) in {:?}", pitches);
    }

    #[test]
    fn test_onnx_vocal_mdx_separation_runs_cleanly() {
        // Test 2 seconds stereo audio through UVR-MDX-NET-Voc_FT.onnx
        let sr = WORK_SAMPLE_RATE as usize;
        let n = sr * 2;
        let mut l = vec![0.0f32; n];
        let mut r = vec![0.0f32; n];
        for i in 0..n {
            let t = i as f32 / sr as f32;
            let v = (2.0 * PI * 440.0 * t).sin() * 0.3;
            l[i] = v;
            r[i] = v;
        }
        let (vl, vr) = separate_vocals_mdx(&l, &r, |_, _| {}).expect("mdx vocal separation");
        assert_eq!(vl.len(), n);
        assert_eq!(vr.len(), n);
        assert!(vl.iter().all(|x| x.is_finite()));
    }
}
