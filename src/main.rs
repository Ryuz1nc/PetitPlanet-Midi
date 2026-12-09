#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod ai_transcribe;
mod audio_decode;
mod audio_synth;
mod midi_engine;
mod tile_converter;

use std::path::PathBuf;
use std::process::Command;
use std::sync::{Arc, Mutex};
#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;

const REPO_URL: &str = "https://github.com/Ryuz1nc/PetitPlanet-Midi";
const REPO_RELEASES_API: &str =
    "https://api.github.com/repos/Ryuz1nc/PetitPlanet-Midi/releases/latest";
const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use serde::Serialize;
use tauri::{Emitter, State, WindowEvent};

use ai_transcribe::{
    check_model_status, export_song_to_midi_bytes, separate_audio_clip_vocals,
    transcribe_audio_clip_with_cache, ModelStatus, TranscribeOptions,
};
use audio_decode::{
    compute_waveform_peaks, decode_audio_file, encode_mono_wav_44100, encode_stereo_wav_44100,
    DecodedAudio, WORK_SAMPLE_RATE,
};
use audio_synth::{render_original_clip_wav, render_tile_dyad_wav, render_tile_simulation_wav};
use midi_engine::{build_sample_song, load_midi_file, MidiSong, TrackInfo};
use tile_converter::{
    convert_midi_to_tiles, edit_delete_space, edit_delete_tile, edit_insert_space,
    edit_nudge_tile, edit_set_tile, edit_transpose_tile, format_text_blueprint,
    suggest_one_octave_band, suggest_velocity_threshold, ConversionConfig, ConversionResult,
    TileSpec, TILE_SPECS,
};

const MAX_UNDO_STEPS: usize = 60;

struct IsolatedVocalsCache {
    audio_path: String,
    audio_name: String,
    start_sec: f64,
    end_sec: f64,
    left: Vec<f32>,
    right: Vec<f32>,
    peaks: Vec<f32>,
}

struct AppState {
    song: Option<MidiSong>,
    config: ConversionConfig,
    result: Option<ConversionResult>,
    undo_stack: Vec<ConversionResult>,
    redo_stack: Vec<ConversionResult>,
    manual_edit_count: usize,
    loaded_audio: Option<Arc<DecodedAudio>>,
    isolated_vocals: Option<IsolatedVocalsCache>,
    song_vocals_attached: bool,
}

impl Default for AppState {
    fn default() -> Self {
        Self {
            song: None,
            config: ConversionConfig::default(),
            result: None,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            manual_edit_count: 0,
            loaded_audio: None,
            isolated_vocals: None,
            song_vocals_attached: false,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
struct PianoNoteView {
    start_sec: f64,
    end_sec: f64,
    pitch: u8,
}

#[derive(Debug, Clone, Serialize)]
struct BarPoint {
    bar: usize,
    sec: f64,
}

#[derive(Debug, Clone, Serialize)]
struct SongView {
    name: String,
    duration_sec: f64,
    total_bars: f64,
    primary_bpm: f64,
    tracks: Vec<TrackInfo>,
    piano_notes: Vec<PianoNoteView>,
    bar_points: Vec<BarPoint>,
}

#[derive(Debug, Clone, Serialize)]
struct StateResponse {
    song: Option<SongView>,
    config: ConversionConfig,
    result: Option<ConversionResult>,
    can_undo: bool,
    can_redo: bool,
    manual_edit_count: usize,
    tile_specs: Vec<TileSpec>,
    has_isolated_vocals: bool,
}

#[derive(Debug, Clone, Serialize)]
struct AudioResponse {
    wav_base64: String,
    duration_sec: f64,
}

#[derive(Debug, Clone, Serialize)]
struct AudioLoadedView {
    name: String,
    path: String,
    duration_sec: f64,
    peaks: Vec<f32>,
    model_status: ModelStatus,
    has_isolated_vocals: bool,
}

#[derive(Debug, Clone, Serialize)]
struct VocalSeparationView {
    start_sec: f64,
    end_sec: f64,
    duration_sec: f64,
    peaks: Vec<f32>,
}

#[derive(Debug, Clone, Serialize)]
struct TranscribeProgressEvent {
    progress: f32,
    message: String,
}

#[derive(Debug, Clone, Serialize)]
struct EditMoveResponse {
    state: StateResponse,
    moved_slot: Option<usize>,
    audition_tiles: Vec<usize>,
}

fn build_song_view(song: &MidiSong, track_index: Option<usize>) -> SongView {
    let notes = song.get_notes(track_index, 0.0, None, true);
    let piano_notes = notes
        .into_iter()
        .map(|n| PianoNoteView {
            start_sec: n.start_sec,
            end_sec: n.end_sec,
            pitch: n.pitch,
        })
        .collect();

    let max_bar = song.total_bars.ceil().max(1.0) as usize;
    let bar_points = (1..=max_bar + 1)
        .map(|b| BarPoint {
            bar: b,
            sec: song.bar_to_sec(b as f64),
        })
        .collect();

    SongView {
        name: song.name.clone(),
        duration_sec: song.duration_sec,
        total_bars: song.total_bars,
        primary_bpm: song.primary_bpm,
        tracks: song.tracks.clone(),
        piano_notes,
        bar_points,
    }
}

fn snapshot_state(st: &AppState) -> StateResponse {
    let song_view = st
        .song
        .as_ref()
        .map(|s| build_song_view(s, st.config.track_index));
    StateResponse {
        song: song_view,
        config: st.config.clone(),
        result: st.result.clone(),
        can_undo: !st.undo_stack.is_empty(),
        can_redo: !st.redo_stack.is_empty(),
        manual_edit_count: st.manual_edit_count,
        tile_specs: TILE_SPECS.to_vec(),
        has_isolated_vocals: st.song_vocals_attached && st.isolated_vocals.is_some(),
    }
}

fn apply_new_song(st: &mut AppState, song: MidiSong) {
    st.song_vocals_attached = false;
    let melodic: Vec<&TrackInfo> = song.tracks.iter().filter(|t| !t.is_percussion).collect();
    if st.config.layout_mode == "dual" {
        st.config.track_index = None;
    } else if melodic.len() > 1 {
        st.config.track_index = Some(melodic[0].index);
    } else {
        st.config.track_index = None;
    }

    st.config.clip_start_sec = 0.0;
    st.config.clip_end_sec = Some(song.duration_sec);
    st.config.pitch_min = None;
    st.config.pitch_max = None;
    st.config.min_melody_velocity = 0;

    let res = convert_midi_to_tiles(&song, &st.config);
    if st.config.auto_transpose {
        st.config.manual_transpose = res.effective_transpose;
    }
    if st.config.auto_tiles_per_beat {
        st.config.tiles_per_beat = res.effective_tiles_per_beat;
    }

    st.song = Some(song);
    st.result = Some(res);
    st.undo_stack.clear();
    st.redo_stack.clear();
    st.manual_edit_count = 0;
}

fn push_undo(st: &mut AppState) {
    if let Some(ref res) = st.result {
        st.undo_stack.push(res.clone());
        if st.undo_stack.len() > MAX_UNDO_STEPS {
            st.undo_stack.remove(0);
        }
        st.redo_stack.clear();
    }
}

#[derive(Debug, Clone, Serialize)]
struct AppAboutInfo {
    name: String,
    version: String,
    repo_url: String,
    releases_url: String,
    issues_url: String,
    models_dir: String,
    model_status: ModelStatus,
}

#[derive(Debug, Clone, Serialize)]
struct UpdateCheckResult {
    current_version: String,
    latest_version: String,
    has_update: bool,
    release_name: String,
    release_notes: String,
    release_url: String,
    published_at: String,
}

fn parse_semver_tuple(v: &str) -> (u32, u32, u32) {
    let trimmed = v.trim().trim_start_matches(['v', 'V']);
    let core = trimmed.split(['-', '+']).next().unwrap_or("");
    let mut parts = core.split('.');
    let major = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    let minor = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    let patch = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    (major, minor, patch)
}

#[tauri::command]
fn get_app_info() -> AppAboutInfo {
    let st = check_model_status();
    AppAboutInfo {
        name: "PetitPlanet-Midi".into(),
        version: APP_VERSION.into(),
        repo_url: REPO_URL.into(),
        releases_url: format!("{REPO_URL}/releases"),
        issues_url: format!("{REPO_URL}/issues"),
        models_dir: st.models_dir.clone(),
        model_status: st,
    }
}

#[tauri::command]
async fn check_github_update() -> Result<UpdateCheckResult, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let mut cmd = Command::new("curl.exe");
        cmd.args([
            "-fsSL",
            "--max-time",
            "10",
            "-H",
            "Accept: application/vnd.github+json",
            "-H",
            "User-Agent: PetitPlanet-Midi-Updater",
            REPO_RELEASES_API,
        ]);
        #[cfg(target_os = "windows")]
        cmd.creation_flags(CREATE_NO_WINDOW);

        let output = cmd
            .output()
            .map_err(|e| format!("无法启动网络请求工具 (curl.exe): {e}"))?;
        if !output.status.success() {
            let err = String::from_utf8_lossy(&output.stderr);
            return Err(format!("检查更新失败，请检查网络连接或稍后重试 ({})", err.trim()));
        }

        let json: serde_json::Value = serde_json::from_slice(&output.stdout)
            .map_err(|e| format!("解析 GitHub Release 响应失败: {e}"))?;
        let tag = json
            .get("tag_name")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        if tag.is_empty() {
            return Err("未在 GitHub 仓库中找到已发布的 Release 版本".into());
        }
        let release_name = json
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or(&tag)
            .to_string();
        let release_notes = json
            .get("body")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .chars()
            .take(500)
            .collect();
        let release_url = json
            .get("html_url")
            .and_then(|v| v.as_str())
            .unwrap_or(&format!("{REPO_URL}/releases"))
            .to_string();
        let published_at = json
            .get("published_at")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();

        let cur_v = parse_semver_tuple(APP_VERSION);
        let lat_v = parse_semver_tuple(&tag);
        let latest_clean = tag.trim_start_matches(['v', 'V']).to_string();

        Ok(UpdateCheckResult {
            current_version: APP_VERSION.into(),
            latest_version: latest_clean,
            has_update: lat_v > cur_v,
            release_name,
            release_notes,
            release_url,
            published_at,
        })
    })
    .await
    .map_err(|e| format!("检查更新任务异常: {e}"))?
}

#[tauri::command]
fn open_external_url(url: String) -> Result<(), String> {
    if !url.starts_with(REPO_URL) {
        return Err("仅允许打开本项目 GitHub 官方页面".into());
    }
    let mut cmd = Command::new("explorer.exe");
    cmd.arg(&url);
    #[cfg(target_os = "windows")]
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd.spawn()
        .map_err(|e| format!("打开浏览器失败: {e}"))?;
    Ok(())
}

#[tauri::command]
fn open_app_folder(target: String) -> Result<(), String> {
    let dir = if target == "models" {
        let st = check_model_status();
        let p = PathBuf::from(&st.models_dir);
        if p.is_dir() {
            p
        } else {
            std::env::current_exe()
                .ok()
                .and_then(|e| e.parent().map(|d| d.to_path_buf()))
                .unwrap_or_else(|| PathBuf::from("."))
        }
    } else {
        std::env::current_exe()
            .ok()
            .and_then(|e| e.parent().map(|d| d.to_path_buf()))
            .unwrap_or_else(|| PathBuf::from("."))
    };
    let mut cmd = Command::new("explorer.exe");
    cmd.arg(dir);
    #[cfg(target_os = "windows")]
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd.spawn()
        .map_err(|e| format!("打开文件夹失败: {e}"))?;
    Ok(())
}

#[tauri::command]
fn get_model_status() -> ModelStatus {
    check_model_status()
}

#[tauri::command]
fn load_sample_song(sample_id: String, state: State<Mutex<AppState>>) -> Result<StateResponse, String> {
    let mut st = state.lock().map_err(|e| e.to_string())?;
    let song = build_sample_song(&sample_id);
    apply_new_song(&mut st, song);
    Ok(snapshot_state(&st))
}

#[tauri::command]
fn open_midi_dialog(state: State<Mutex<AppState>>) -> Result<Option<StateResponse>, String> {
    let picked = rfd::FileDialog::new()
        .set_title("选择 MIDI 文件")
        .add_filter("MIDI 文件", &["mid", "midi"])
        .pick_file();

    let Some(path) = picked else {
        return Ok(None);
    };
    let song = load_midi_file(&path)?;
    let mut st = state.lock().map_err(|e| e.to_string())?;
    apply_new_song(&mut st, song);
    Ok(Some(snapshot_state(&st)))
}

#[tauri::command]
fn load_midi_path(path: String, state: State<Mutex<AppState>>) -> Result<StateResponse, String> {
    let song = load_midi_file(&PathBuf::from(&path))?;
    let mut st = state.lock().map_err(|e| e.to_string())?;
    apply_new_song(&mut st, song);
    Ok(snapshot_state(&st))
}

#[tauri::command]
async fn open_audio_dialog(
    state: State<'_, Mutex<AppState>>,
) -> Result<Option<AudioLoadedView>, String> {
    let picked = rfd::FileDialog::new()
        .set_title("选择 MP3 / 音频文件（钢琴曲或流行歌曲）")
        .add_filter("音频文件", &["mp3", "wav", "flac", "ogg", "m4a"])
        .pick_file();

    let Some(path) = picked else {
        return Ok(None);
    };
    let decoded = tauri::async_runtime::spawn_blocking(move || decode_audio_file(&path))
        .await
        .map_err(|e| format!("后台解码线程异常: {e}"))??;

    let peaks = decoded.waveform_peaks(480);
    let view = AudioLoadedView {
        name: decoded.name.clone(),
        path: decoded.path.clone(),
        duration_sec: decoded.duration_sec,
        peaks,
        model_status: check_model_status(),
        has_isolated_vocals: false,
    };

    let mut st = state.lock().map_err(|e| e.to_string())?;
    st.loaded_audio = Some(Arc::new(decoded));
    st.isolated_vocals = None;
    Ok(Some(view))
}

#[tauri::command]
async fn load_audio_path(
    path: String,
    state: State<'_, Mutex<AppState>>,
) -> Result<AudioLoadedView, String> {
    let p = PathBuf::from(&path);
    let decoded = tauri::async_runtime::spawn_blocking(move || decode_audio_file(&p))
        .await
        .map_err(|e| format!("后台解码线程异常: {e}"))??;

    let peaks = decoded.waveform_peaks(480);
    let view = AudioLoadedView {
        name: decoded.name.clone(),
        path: decoded.path.clone(),
        duration_sec: decoded.duration_sec,
        peaks,
        model_status: check_model_status(),
        has_isolated_vocals: false,
    };

    let mut st = state.lock().map_err(|e| e.to_string())?;
    st.loaded_audio = Some(Arc::new(decoded));
    st.isolated_vocals = None;
    Ok(view)
}

#[tauri::command]
fn render_audio_source_preview(
    start_sec: f64,
    end_sec: f64,
    use_vocals: bool,
    state: State<Mutex<AppState>>,
) -> Result<AudioResponse, String> {
    let st = state.lock().map_err(|e| e.to_string())?;
    if use_vocals {
        let cache = st
            .isolated_vocals
            .as_ref()
            .ok_or_else(|| "尚未生成分离人声，请先点击「先分离人声」或运行人声模式转写".to_string())?;
        let wav = encode_mono_wav_44100(&cache.left, &cache.right);
        let dur = cache.left.len() as f64 / WORK_SAMPLE_RATE as f64;
        return Ok(AudioResponse {
            wav_base64: B64.encode(&wav),
            duration_sec: dur,
        });
    }
    let audio = st
        .loaded_audio
        .as_ref()
        .ok_or_else(|| "请先打开一个 MP3 / 音频文件".to_string())?;
    let (l, r) = audio.slice_range(start_sec, end_sec);
    let dur = l.len() as f64 / audio.sample_rate as f64;
    let wav = encode_mono_wav_44100(&l, &r);
    Ok(AudioResponse {
        wav_base64: B64.encode(&wav),
        duration_sec: dur,
    })
}

#[tauri::command]
async fn separate_loaded_audio_vocals(
    start_sec: f64,
    end_sec: f64,
    window: tauri::Window,
    state: State<'_, Mutex<AppState>>,
) -> Result<VocalSeparationView, String> {
    let audio_arc = {
        let st = state.lock().map_err(|e| e.to_string())?;
        st.loaded_audio
            .clone()
            .ok_or_else(|| "请先导入一个 MP3 / 音频文件".to_string())?
    };

    let win_clone = window.clone();
    let audio_for_job = audio_arc.clone();
    let (vl, vr, s, e) = tauri::async_runtime::spawn_blocking(move || {
        separate_audio_clip_vocals(&audio_for_job, start_sec, end_sec, |progress, message| {
            let _ = win_clone.emit(
                "transcribe-progress",
                TranscribeProgressEvent {
                    progress,
                    message: message.to_string(),
                },
            );
        })
    })
    .await
    .map_err(|err| format!("后台人声分离线程异常: {err}"))??;

    let peaks = compute_waveform_peaks(&vl, &vr, 240);
    let duration_sec = vl.len() as f64 / WORK_SAMPLE_RATE as f64;
    let view = VocalSeparationView {
        start_sec: s,
        end_sec: e,
        duration_sec,
        peaks: peaks.clone(),
    };

    let mut st = state.lock().map_err(|err| err.to_string())?;
    st.isolated_vocals = Some(IsolatedVocalsCache {
        audio_path: audio_arc.path.clone(),
        audio_name: audio_arc.name.clone(),
        start_sec: s,
        end_sec: e,
        left: vl,
        right: vr,
        peaks,
    });
    Ok(view)
}

#[tauri::command]
fn get_vocal_separation_view(
    state: State<Mutex<AppState>>,
) -> Result<Option<VocalSeparationView>, String> {
    let st = state.lock().map_err(|e| e.to_string())?;
    Ok(st.isolated_vocals.as_ref().map(|c| VocalSeparationView {
        start_sec: c.start_sec,
        end_sec: c.end_sec,
        duration_sec: c.left.len() as f64 / WORK_SAMPLE_RATE as f64,
        peaks: c.peaks.clone(),
    }))
}

#[tauri::command]
fn export_vocals_wav_dialog(state: State<Mutex<AppState>>) -> Result<Option<String>, String> {
    let (default_name, bytes) = {
        let st = state.lock().map_err(|e| e.to_string())?;
        let cache = st
            .isolated_vocals
            .as_ref()
            .ok_or_else(|| "当前没有已分离的人声音频".to_string())?;
        let wav = encode_stereo_wav_44100(&cache.left, &cache.right);
        (format!("{}_分离人声.wav", cache.audio_name), wav)
    };
    let picked = rfd::FileDialog::new()
        .set_title("导出分离人声音频 (.wav)")
        .set_file_name(&default_name)
        .add_filter("WAV 音频", &["wav"])
        .save_file();
    let Some(path) = picked else {
        return Ok(None);
    };
    std::fs::write(&path, bytes).map_err(|e| format!("写入 WAV 文件失败: {e}"))?;
    Ok(Some(path.to_string_lossy().to_string()))
}

#[tauri::command]
fn render_audio_vocals_for_song(state: State<Mutex<AppState>>) -> Result<AudioResponse, String> {
    let st = state.lock().map_err(|e| e.to_string())?;
    if !st.song_vocals_attached {
        return Err("当前曲目没有关联的分离人声".into());
    }
    let cache = st
        .isolated_vocals
        .as_ref()
        .ok_or_else(|| "尚未生成分离人声".to_string())?;
    let res = st.result.as_ref().ok_or("尚未加载曲目")?;
    let total = cache.left.len().min(cache.right.len());
    let sr = WORK_SAMPLE_RATE as f64;
    let s = ((res.clip_origin_sec.max(0.0) * sr).round() as usize).min(total);
    let end_sec = st
        .config
        .clip_end_sec
        .unwrap_or(total as f64 / sr)
        .max(res.clip_origin_sec);
    let e = ((end_sec * sr).round() as usize).clamp(s, total);
    let (sl, sr_ch) = if e > s {
        (&cache.left[s..e], &cache.right[s..e])
    } else {
        (&cache.left[..total], &cache.right[..total])
    };
    let dur = sl.len() as f64 / sr;
    let wav = encode_mono_wav_44100(sl, sr_ch);
    Ok(AudioResponse {
        wav_base64: B64.encode(&wav),
        duration_sec: dur,
    })
}

#[tauri::command]
async fn transcribe_loaded_audio(
    options: TranscribeOptions,
    window: tauri::Window,
    state: State<'_, Mutex<AppState>>,
) -> Result<StateResponse, String> {
    let (audio_arc, cached_vocals) = {
        let st = state.lock().map_err(|e| e.to_string())?;
        let audio = st
            .loaded_audio
            .clone()
            .ok_or_else(|| "请先导入一个 MP3 / 音频文件".to_string())?;
        let clamped_s = options.start_sec.max(0.0).min(audio.duration_sec);
        let clamped_e = options.end_sec.max(clamped_s + 0.5).min(audio.duration_sec);
        let cached = if options.mode == "vocal_melody" {
            st.isolated_vocals.as_ref().and_then(|c| {
                if c.audio_path == audio.path
                    && (c.start_sec - clamped_s).abs() < 0.06
                    && (c.end_sec - clamped_e).abs() < 0.06
                {
                    Some((c.left.clone(), c.right.clone()))
                } else {
                    None
                }
            })
        } else {
            None
        };
        (audio, cached)
    };

    let start_clamped = options.start_sec.max(0.0).min(audio_arc.duration_sec);
    let end_clamped = options
        .end_sec
        .max(start_clamped + 0.5)
        .min(audio_arc.duration_sec);
    let win_clone = window.clone();
    let audio_for_job = audio_arc.clone();
    let (song, vocals) = tauri::async_runtime::spawn_blocking(move || {
        transcribe_audio_clip_with_cache(
            &audio_for_job,
            &options,
            cached_vocals,
            |progress, message| {
                let _ = win_clone.emit(
                    "transcribe-progress",
                    TranscribeProgressEvent {
                        progress,
                        message: message.to_string(),
                    },
                );
            },
        )
    })
    .await
    .map_err(|e| format!("AI 转写任务执行失败: {e}"))??;

    let mut st = state.lock().map_err(|e| e.to_string())?;
    let has_voc = vocals.is_some();
    if let Some((vl, vr)) = vocals {
        let peaks = compute_waveform_peaks(&vl, &vr, 240);
        st.isolated_vocals = Some(IsolatedVocalsCache {
            audio_path: audio_arc.path.clone(),
            audio_name: audio_arc.name.clone(),
            start_sec: start_clamped,
            end_sec: end_clamped,
            left: vl,
            right: vr,
            peaks,
        });
    }
    apply_new_song(&mut st, song);
    st.song_vocals_attached = has_voc;
    Ok(snapshot_state(&st))
}

#[tauri::command]
fn export_midi_dialog(state: State<Mutex<AppState>>) -> Result<Option<String>, String> {
    let (default_name, bytes) = {
        let st = state.lock().map_err(|e| e.to_string())?;
        let song = st.song.as_ref().ok_or("当前没有可导出的 MIDI 曲目")?;
        let bytes = export_song_to_midi_bytes(song)?;
        (format!("{}.mid", song.name), bytes)
    };
    let picked = rfd::FileDialog::new()
        .set_title("导出标准 MIDI 文件 (.mid)")
        .set_file_name(&default_name)
        .add_filter("MIDI 文件", &["mid"])
        .save_file();
    let Some(path) = picked else {
        return Ok(None);
    };
    std::fs::write(&path, bytes).map_err(|e| format!("写入 MIDI 文件失败: {e}"))?;
    Ok(Some(path.to_string_lossy().to_string()))
}

#[tauri::command]
fn update_config(config: ConversionConfig, state: State<Mutex<AppState>>) -> Result<StateResponse, String> {
    let mut st = state.lock().map_err(|e| e.to_string())?;
    st.config = config;
    if let Some(ref song) = st.song {
        let res = convert_midi_to_tiles(song, &st.config);
        if st.config.auto_transpose {
            st.config.manual_transpose = res.effective_transpose;
        }
        if st.config.auto_tiles_per_beat {
            st.config.tiles_per_beat = res.effective_tiles_per_beat;
        }
        st.result = Some(res);
        st.undo_stack.clear();
        st.redo_stack.clear();
        st.manual_edit_count = 0;
    }
    Ok(snapshot_state(&st))
}

#[tauri::command]
fn auto_one_octave_band(state: State<Mutex<AppState>>) -> Result<StateResponse, String> {
    let mut st = state.lock().map_err(|e| e.to_string())?;
    let band = st
        .song
        .as_ref()
        .and_then(|s| suggest_one_octave_band(s, &st.config));
    if let Some((lo, hi)) = band {
        st.config.pitch_min = Some(lo);
        st.config.pitch_max = Some(hi);
        if let Some(ref song) = st.song {
            let res = convert_midi_to_tiles(song, &st.config);
            if st.config.auto_transpose {
                st.config.manual_transpose = res.effective_transpose;
            }
            st.result = Some(res);
            st.undo_stack.clear();
            st.redo_stack.clear();
            st.manual_edit_count = 0;
        }
    }
    Ok(snapshot_state(&st))
}

#[tauri::command]
fn auto_detect_velocity(state: State<Mutex<AppState>>) -> Result<StateResponse, String> {
    let mut st = state.lock().map_err(|e| e.to_string())?;
    let thresh = st
        .result
        .as_ref()
        .map(|r| suggest_velocity_threshold(&r.clip_notes))
        .unwrap_or(0);
    st.config.min_melody_velocity = thresh;
    if let Some(ref song) = st.song {
        let res = convert_midi_to_tiles(song, &st.config);
        st.result = Some(res);
        st.undo_stack.clear();
        st.redo_stack.clear();
        st.manual_edit_count = 0;
    }
    Ok(snapshot_state(&st))
}

#[tauri::command]
fn edit_set_tile_cmd(
    slot_idx: usize,
    lane: String,
    tile_idx: usize,
    state: State<Mutex<AppState>>,
) -> Result<EditMoveResponse, String> {
    let mut st = state.lock().map_err(|e| e.to_string())?;
    push_undo(&mut st);
    let mut audition = Vec::new();
    let ok = if let Some(ref mut res) = st.result {
        let changed = edit_set_tile(res, slot_idx, &lane, tile_idx);
        if changed {
            if let Some(step) = res.steps.get(slot_idx) {
                if let Some(ref p) = step.primary {
                    audition.push(p.tile_index);
                }
                if let Some(ref s) = step.secondary {
                    audition.push(s.tile_index);
                }
            }
        }
        changed
    } else {
        false
    };
    if ok {
        st.manual_edit_count += 1;
    } else {
        st.undo_stack.pop();
    }
    if audition.is_empty() {
        audition.push(tile_idx.min(7));
    }
    Ok(EditMoveResponse {
        state: snapshot_state(&st),
        moved_slot: Some(slot_idx),
        audition_tiles: audition,
    })
}

#[tauri::command]
fn edit_delete_tile_cmd(
    slot_idx: usize,
    lane: String,
    state: State<Mutex<AppState>>,
) -> Result<StateResponse, String> {
    let mut st = state.lock().map_err(|e| e.to_string())?;
    push_undo(&mut st);
    let ok = st
        .result
        .as_mut()
        .map(|res| edit_delete_tile(res, slot_idx, &lane))
        .unwrap_or(false);
    if ok {
        st.manual_edit_count += 1;
    } else {
        st.undo_stack.pop();
    }
    Ok(snapshot_state(&st))
}

#[tauri::command]
fn edit_transpose_tile_cmd(
    slot_idx: usize,
    lane: String,
    delta: i32,
    state: State<Mutex<AppState>>,
) -> Result<EditMoveResponse, String> {
    let mut st = state.lock().map_err(|e| e.to_string())?;
    push_undo(&mut st);
    let new_ti = st
        .result
        .as_mut()
        .and_then(|res| edit_transpose_tile(res, slot_idx, &lane, delta));
    let mut audition = Vec::new();
    if let Some(ti) = new_ti {
        st.manual_edit_count += 1;
        audition.push(ti);
    } else {
        st.undo_stack.pop();
    }
    Ok(EditMoveResponse {
        state: snapshot_state(&st),
        moved_slot: Some(slot_idx),
        audition_tiles: audition,
    })
}

#[tauri::command]
fn edit_nudge_tile_cmd(
    slot_idx: usize,
    lane: String,
    delta_slots: i32,
    state: State<Mutex<AppState>>,
) -> Result<EditMoveResponse, String> {
    let mut st = state.lock().map_err(|e| e.to_string())?;
    push_undo(&mut st);
    let moved = st
        .result
        .as_mut()
        .and_then(|res| edit_nudge_tile(res, slot_idx, &lane, delta_slots));
    if moved.is_some() {
        st.manual_edit_count += 1;
    } else {
        st.undo_stack.pop();
    }
    Ok(EditMoveResponse {
        state: snapshot_state(&st),
        moved_slot: moved,
        audition_tiles: Vec::new(),
    })
}

#[tauri::command]
fn edit_insert_space_cmd(slot_idx: usize, state: State<Mutex<AppState>>) -> Result<EditMoveResponse, String> {
    let mut st = state.lock().map_err(|e| e.to_string())?;
    push_undo(&mut st);
    let ok = st
        .result
        .as_mut()
        .map(|res| edit_insert_space(res, slot_idx, 1))
        .unwrap_or(false);
    if ok {
        st.manual_edit_count += 1;
    } else {
        st.undo_stack.pop();
    }
    Ok(EditMoveResponse {
        state: snapshot_state(&st),
        moved_slot: if ok { Some(slot_idx + 1) } else { None },
        audition_tiles: Vec::new(),
    })
}

#[tauri::command]
fn edit_delete_space_cmd(slot_idx: usize, state: State<Mutex<AppState>>) -> Result<EditMoveResponse, String> {
    let mut st = state.lock().map_err(|e| e.to_string())?;
    push_undo(&mut st);
    let ok = st
        .result
        .as_mut()
        .map(|res| edit_delete_space(res, slot_idx, 1))
        .unwrap_or(false);
    if ok {
        st.manual_edit_count += 1;
    } else {
        st.undo_stack.pop();
    }
    Ok(EditMoveResponse {
        state: snapshot_state(&st),
        moved_slot: if ok { Some(slot_idx) } else { None },
        audition_tiles: Vec::new(),
    })
}

#[tauri::command]
fn undo_edit_cmd(state: State<Mutex<AppState>>) -> Result<StateResponse, String> {
    let mut st = state.lock().map_err(|e| e.to_string())?;
    if let Some(prev) = st.undo_stack.pop() {
        if let Some(cur) = st.result.replace(prev) {
            st.redo_stack.push(cur);
        }
        st.manual_edit_count = st.manual_edit_count.saturating_sub(1);
    }
    Ok(snapshot_state(&st))
}

#[tauri::command]
fn redo_edit_cmd(state: State<Mutex<AppState>>) -> Result<StateResponse, String> {
    let mut st = state.lock().map_err(|e| e.to_string())?;
    if let Some(next) = st.redo_stack.pop() {
        if let Some(cur) = st.result.replace(next) {
            st.undo_stack.push(cur);
        }
        st.manual_edit_count += 1;
    }
    Ok(snapshot_state(&st))
}

#[tauri::command]
fn reset_edits_cmd(state: State<Mutex<AppState>>) -> Result<StateResponse, String> {
    let mut st = state.lock().map_err(|e| e.to_string())?;
    if let Some(ref song) = st.song {
        let res = convert_midi_to_tiles(song, &st.config);
        st.result = Some(res);
        st.undo_stack.clear();
        st.redo_stack.clear();
        st.manual_edit_count = 0;
    }
    Ok(snapshot_state(&st))
}

#[tauri::command]
fn render_audio_original(
    sync_player_speed: bool,
    state: State<Mutex<AppState>>,
) -> Result<AudioResponse, String> {
    let st = state.lock().map_err(|e| e.to_string())?;
    let res = st.result.as_ref().ok_or("尚未加载 MIDI")?;
    let ratio = if sync_player_speed { res.tempo_ratio } else { 1.0 };
    let (wav, dur) = render_original_clip_wav(&res.clip_notes, res.clip_origin_sec, ratio);
    Ok(AudioResponse {
        wav_base64: B64.encode(&wav),
        duration_sec: dur,
    })
}

#[tauri::command]
fn render_audio_tiles(
    include_footsteps: bool,
    state: State<Mutex<AppState>>,
) -> Result<AudioResponse, String> {
    let st = state.lock().map_err(|e| e.to_string())?;
    let res = st.result.as_ref().ok_or("尚未加载 MIDI")?;
    let (wav, dur) = render_tile_simulation_wav(res, include_footsteps);
    Ok(AudioResponse {
        wav_base64: B64.encode(&wav),
        duration_sec: dur,
    })
}

#[tauri::command]
fn render_audio_dyad(tile_indices: Vec<usize>) -> AudioResponse {
    let wav = render_tile_dyad_wav(&tile_indices);
    AudioResponse {
        wav_base64: B64.encode(&wav),
        duration_sec: 1.35,
    }
}

#[tauri::command]
fn get_text_blueprint(label_mode: String, state: State<Mutex<AppState>>) -> Result<String, String> {
    let st = state.lock().map_err(|e| e.to_string())?;
    let song = st.song.as_ref().ok_or("尚未加载 MIDI")?;
    let res = st.result.as_ref().ok_or("尚未生成地砖")?;
    Ok(format_text_blueprint(&song.name, res, &label_mode))
}

#[tauri::command]
fn save_png_blueprint(
    png_base64: String,
    default_name: String,
) -> Result<Option<String>, String> {
    let bytes = B64
        .decode(png_base64.trim())
        .map_err(|e| format!("解码 PNG 数据失败: {e}"))?;
    let picked = rfd::FileDialog::new()
        .set_title("保存音乐地砖铺设蓝图 PNG")
        .set_file_name(&default_name)
        .add_filter("PNG 图片", &["png"])
        .save_file();
    let Some(path) = picked else {
        return Ok(None);
    };
    std::fs::write(&path, bytes).map_err(|e| format!("写入 PNG 失败: {e}"))?;
    Ok(Some(path.to_string_lossy().to_string()))
}

fn main() {
    tauri::Builder::default()
        .manage(Mutex::new(AppState::default()))
        .on_window_event(|window, event| {
            if let WindowEvent::DragDrop(tauri::DragDropEvent::Drop { paths, .. }) = event {
                for p in paths {
                    let ext = p
                        .extension()
                        .and_then(|e| e.to_str())
                        .unwrap_or("")
                        .to_ascii_lowercase();
                    if ext == "mid" || ext == "midi" {
                        let _ = window.emit("midi-file-dropped", p.to_string_lossy().to_string());
                        break;
                    }
                    if matches!(ext.as_str(), "mp3" | "wav" | "flac" | "ogg" | "m4a") {
                        let _ = window.emit("audio-file-dropped", p.to_string_lossy().to_string());
                        break;
                    }
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            get_app_info,
            check_github_update,
            open_external_url,
            open_app_folder,
            get_model_status,
            load_sample_song,
            open_midi_dialog,
            load_midi_path,
            open_audio_dialog,
            load_audio_path,
            render_audio_source_preview,
            separate_loaded_audio_vocals,
            get_vocal_separation_view,
            export_vocals_wav_dialog,
            render_audio_vocals_for_song,
            transcribe_loaded_audio,
            export_midi_dialog,
            update_config,
            auto_one_octave_band,
            auto_detect_velocity,
            edit_set_tile_cmd,
            edit_delete_tile_cmd,
            edit_transpose_tile_cmd,
            edit_nudge_tile_cmd,
            edit_insert_space_cmd,
            edit_delete_space_cmd,
            undo_edit_cmd,
            redo_edit_cmd,
            reset_edits_cmd,
            render_audio_original,
            render_audio_tiles,
            render_audio_dyad,
            get_text_blueprint,
            save_png_blueprint,
        ])
        .run(tauri::generate_context!())
        .expect("启动星布谷地音乐地砖转换器失败");
}
