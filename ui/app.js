/* 星布谷地 · 音乐地砖 MIDI 转换器 (Rust + Tauri 2 现代前端交互引擎) */

const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

const VALID_TPB_FULL = [1, 2, 3, 4, 6, 8];
const VALID_TPB_HALF = [1, 1.5, 2, 2.5, 3, 3.5, 4, 5, 6, 8];
const NOTE_NAMES_12 = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"];

const app = {
  state: null,       // StateResponse from Rust
  labelMode: "solfege",
  cellSize: 46,
  scrollX: 0,        // horizontal pixel scroll offset on runway
  selectedSlot: -1,
  selectedLane: "primary",
  hoverSlot: -1,
  syncingUI: false,

  // Web Audio playback
  audioCtx: null,
  gainNode: null,
  curSource: null,
  curBuffer: null,
  playMode: "none",  // "none" | "original" | "tiles"
  playState: "stopped", // "stopped" | "playing" | "paused"
  playDuration: 0,
  playStartCtxTime: 0,
  playOffsetSec: 0,
  playheadPosTiles: null,
  playheadSongSec: null,
  rafId: null,
  scrubbingProgress: false,

  // Canvas drag states
  trimDrag: null,
  trimZoomed: false,
  trimViewStart: 0,
  trimViewEnd: 0,
  trimExpanded: true,
  minimapDragging: false,
  appInfo: null,
  latestReleaseUrl: null,

  // AI Audio-to-MIDI Studio state
  audioInfo: null, // { name, path, duration_sec, peaks, model_status, has_isolated_vocals }
  audioClipStart: 0,
  audioClipEnd: 30,
  audioAiMode: "piano",
  audioBusy: false,
  waveDrag: null,
  vocalView: null, // { start_sec, end_sec, duration_sec, peaks }
  waveViewMode: "overlay", // "original" | "overlay" | "vocals"
  previewSrc: null,
  previewBuffer: null,
  previewKind: "none", // "none" | "original" | "vocals"
  previewPlaying: false,
  previewStartCtxTime: 0,
  previewOffsetSec: 0,
  previewDuration: 0,
  previewClipStart: 0,
  previewRafId: null,
  scrubbingAudioPreview: false,
};

const $ = (id) => document.getElementById(id);

function fmtGrid(v) {
  return Math.abs(v - Math.round(v)) < 1e-6 ? String(Math.round(v)) : v.toFixed(1);
}

function fmtTime(sec) {
  const s = Math.max(0, sec || 0);
  const m = Math.floor(s / 60);
  const r = s - m * 60;
  return `${String(m).padStart(2, "0")}:${r < 10 ? "0" : ""}${r.toFixed(1)}`;
}

function midiName(p) {
  return `${NOTE_NAMES_12[((p % 12) + 12) % 12]}${Math.floor(p / 12) - 1}`;
}

function tileLabels(idx) {
  const spec = app.state.tile_specs[idx];
  if (app.labelMode === "jianpu") return [spec.jianpu, spec.cn_short];
  if (app.labelMode === "solfege") return [spec.solfege, spec.jianpu];
  if (app.labelMode === "note") return [spec.note_name, spec.cn_short];
  return [spec.cn_short, spec.jianpu];
}

function getCss(varName) {
  return getComputedStyle(document.documentElement).getPropertyValue(varName).trim();
}

let toastTimer = null;
function showToast(msg) {
  const el = $("toast");
  el.textContent = msg;
  el.classList.remove("hidden");
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => el.classList.add("hidden"), 2000);
}

// ======================================================================
// Audio Engine (Rust WAV synthesis + Web Audio 60fps synced playback)
// ======================================================================
function volumeToGain(sliderVal) {
  const n = Math.max(0, Math.min(1, Number(sliderVal) / 100));
  return n * n; // Smooth perceptual loudness curve
}

function ensureAudioCtx() {
  if (!app.audioCtx) {
    app.audioCtx = new (window.AudioContext || window.webkitAudioContext)();
    app.gainNode = app.audioCtx.createGain();
    app.gainNode.gain.value = volumeToGain($("rngVolume").value);
    app.gainNode.connect(app.audioCtx.destination);
  }
  if (app.audioCtx.state === "suspended") {
    app.audioCtx.resume();
  }
}

async function decodeBase64Wav(b64) {
  ensureAudioCtx();
  const bin = atob(b64);
  const buf = new ArrayBuffer(bin.length);
  const view = new Uint8Array(buf);
  for (let i = 0; i < bin.length; i++) view[i] = bin.charCodeAt(i);
  return await app.audioCtx.decodeAudioData(buf);
}

async function auditionTiles(tileIndices) {
  if (!tileIndices || tileIndices.length === 0) return;
  try {
    const resp = await invoke("render_audio_dyad", { tileIndices });
    if (!resp.wav_base64) return;
    const audioBuf = await decodeBase64Wav(resp.wav_base64);
    const src = app.audioCtx.createBufferSource();
    src.buffer = audioBuf;
    src.connect(app.gainNode);
    src.start(0);
  } catch (e) {
    console.error("Audition error:", e);
  }
}

function stopPlayback(clearPlayhead = true) {
  if (app.curSource) {
    try { app.curSource.onended = null; app.curSource.stop(); } catch (_) {}
    app.curSource.disconnect();
    app.curSource = null;
  }
  if (app.rafId) {
    cancelAnimationFrame(app.rafId);
    app.rafId = null;
  }
  app.playState = "stopped";
  app.playOffsetSec = 0;
  if (clearPlayhead) {
    app.playheadPosTiles = null;
    app.playheadSongSec = null;
  }
  updateTransportUI();
  renderAllCanvases();
}

function startBufferFrom(offsetSec) {
  if (!app.curBuffer) return;
  ensureAudioCtx();
  if (app.curSource) {
    try { app.curSource.onended = null; app.curSource.stop(); } catch (_) {}
    app.curSource.disconnect();
  }
  const clamped = Math.max(0, Math.min(offsetSec, Math.max(0, app.playDuration - 0.02)));
  const src = app.audioCtx.createBufferSource();
  src.buffer = app.curBuffer;
  src.connect(app.gainNode);
  src.onended = () => {
    if (app.curSource === src && app.playState === "playing") {
      stopPlayback(true);
    }
  };
  app.curSource = src;
  app.playOffsetSec = clamped;
  app.playStartCtxTime = app.audioCtx.currentTime;
  app.playState = "playing";
  src.start(0, clamped);
  updateTransportUI();
  startPlayheadLoop();
}

function currentPlaybackSec() {
  if (app.playState === "playing" && app.audioCtx) {
    return Math.min(app.playDuration, app.playOffsetSec + (app.audioCtx.currentTime - app.playStartCtxTime));
  }
  if (app.playState === "paused") return app.playOffsetSec;
  return 0;
}

function pausePlayback() {
  if (app.playState !== "playing") return;
  app.playOffsetSec = currentPlaybackSec();
  if (app.curSource) {
    try { app.curSource.onended = null; app.curSource.stop(); } catch (_) {}
    app.curSource.disconnect();
    app.curSource = null;
  }
  if (app.rafId) {
    cancelAnimationFrame(app.rafId);
    app.rafId = null;
  }
  app.playState = "paused";
  updateTransportUI();
}

function resumePlayback() {
  if (app.playState !== "paused" || !app.curBuffer) return;
  startBufferFrom(app.playOffsetSec);
}

function seekPlayback(targetSec) {
  if (!app.curBuffer || app.playMode === "none") return;
  const wasPaused = app.playState === "paused";
  startBufferFrom(targetSec);
  if (wasPaused) pausePlayback();
}

async function playOriginal(startSec = 0) {
  if (!app.state?.result) return;
  stopPlayback(false);
  try {
    const syncPlayerSpeed = $("chkSyncOrigSpeed").checked;
    const resp = await invoke("render_audio_original", { syncPlayerSpeed });
    if (!resp.wav_base64) { showToast("当前剪辑区间没有音符"); return; }
    app.curBuffer = await decodeBase64Wav(resp.wav_base64);
    app.playDuration = resp.duration_sec;
    app.playMode = "original";
    startBufferFrom(startSec);
  } catch (e) {
    showToast(`试听失败: ${e}`);
  }
}

async function playTiles(startSec = 0) {
  if (!app.state?.result?.steps?.length) { showToast("当前区间没有可踩踏地砖"); return; }
  stopPlayback(false);
  try {
    const includeFootsteps = $("chkFootsteps").checked;
    const resp = await invoke("render_audio_tiles", { includeFootsteps });
    if (!resp.wav_base64) return;
    app.curBuffer = await decodeBase64Wav(resp.wav_base64);
    app.playDuration = resp.duration_sec;
    app.playMode = "tiles";
    startBufferFrom(startSec);
  } catch (e) {
    showToast(`试听失败: ${e}`);
  }
}

async function playVocalsForSong(startSec = 0) {
  if (!app.state?.has_isolated_vocals) { showToast("当前曲目没有关联的分离人声"); return; }
  stopPlayback(false);
  try {
    const resp = await invoke("render_audio_vocals_for_song");
    if (!resp.wav_base64) return;
    app.curBuffer = await decodeBase64Wav(resp.wav_base64);
    app.playDuration = resp.duration_sec;
    app.playMode = "vocals";
    startBufferFrom(startSec);
  } catch (e) {
    showToast(`试听分离人声失败: ${e}`);
  }
}

function startPlayheadLoop() {
  if (app.rafId) cancelAnimationFrame(app.rafId);
  const tick = () => {
    if (app.playState !== "playing") return;
    const cur = currentPlaybackSec();
    const res = app.state?.result;
    if (res) {
      $("timeReadout").textContent = `${fmtTime(cur)} / ${fmtTime(app.playDuration)}`;
      if (!app.scrubbingProgress && app.playDuration > 0) {
        $("rngProgress").value = Math.round((cur / app.playDuration) * 1000);
      }

      if (app.playMode === "tiles") {
        app.playheadSongSec = res.clip_origin_sec + cur * res.tempo_ratio;
        app.playheadPosTiles = cur * res.effective_tiles_per_sec;
        autoScrollToPosTiles(app.playheadPosTiles, true);
      } else if (app.playMode === "vocals") {
        app.playheadSongSec = res.clip_origin_sec + cur;
        app.playheadPosTiles = (cur * res.effective_tiles_per_sec) / Math.max(0.25, res.tempo_ratio);
      } else {
        const ratio = $("chkSyncOrigSpeed").checked ? res.tempo_ratio : 1.0;
        app.playheadSongSec = res.clip_origin_sec + cur * ratio;
        app.playheadPosTiles = $("chkSyncOrigSpeed").checked
          ? cur * res.effective_tiles_per_sec
          : (cur * res.effective_tiles_per_sec) / Math.max(0.25, res.tempo_ratio);
      }
      renderAllCanvases();
    }
    app.rafId = requestAnimationFrame(tick);
  };
  app.rafId = requestAnimationFrame(tick);
}

function updateTransportUI() {
  const active = app.playState === "playing" || app.playState === "paused";
  $("btnPause").disabled = !active;
  $("btnStop").disabled = !active;
  $("btnPause").textContent = app.playState === "paused" ? "▶ 继续" : "⏸ 暂停";

  if (!active) {
    $("playStatus").textContent = "就绪";
    if (!app.scrubbingProgress) $("rngProgress").value = 0;
    $("timeReadout").textContent = `00:00.0 / ${fmtTime(app.state?.result?.estimated_duration_sec || 0)}`;
  } else {
    const tag = app.playMode === "original" ? "原曲" : (app.playMode === "vocals" ? "人声" : "踩砖");
    const st = app.playState === "playing" ? "播放中" : "已暂停";
    $("playStatus").textContent = `${tag} · ${st}`;
  }
}

// ======================================================================
// State Application & Syncing to Rust Backend
// ======================================================================
function secToBar(sec) {
  const pts = app.state?.song?.bar_points;
  if (!pts || pts.length < 2) return 1.0;
  for (let i = 0; i < pts.length - 1; i++) {
    if (sec <= pts[i + 1].sec || i === pts.length - 2) {
      const span = Math.max(1e-6, pts[i + 1].sec - pts[i].sec);
      return pts[i].bar + Math.max(0, (sec - pts[i].sec) / span);
    }
  }
  return pts[pts.length - 1].bar;
}

function barToSec(bar) {
  const pts = app.state?.song?.bar_points;
  const dur = app.state?.song?.duration_sec || 0;
  if (!pts || pts.length < 2) return 0;
  const b = Math.max(1, bar);
  for (let i = 0; i < pts.length - 1; i++) {
    if (b <= pts[i + 1].bar || i === pts.length - 2) {
      const frac = Math.max(0, b - pts[i].bar);
      return Math.min(dur, pts[i].sec + frac * (pts[i + 1].sec - pts[i].sec));
    }
  }
  return dur;
}

function populateTpbSelect(allowHalf, currentVal) {
  const sel = $("selTpb");
  const vals = allowHalf ? VALID_TPB_HALF : VALID_TPB_FULL;
  sel.innerHTML = "";
  for (const v of vals) {
    const opt = document.createElement("option");
    opt.value = String(v);
    opt.textContent = `${fmtGrid(v)} 格/拍`;
    sel.appendChild(opt);
  }
  let best = vals[0];
  let bestDiff = Infinity;
  for (const v of vals) {
    const d = Math.abs(v - currentVal);
    if (d < bestDiff) { bestDiff = d; best = v; }
  }
  sel.value = String(best);
}

function applyState(newState, keepSelection = false) {
  app.state = newState;
  const { song, config, result, can_undo, can_redo, manual_edit_count } = newState;

  const songKey = song ? `${song.name}|${song.duration_sec}` : "";
  if (songKey !== app.lastSongKey) {
    app.lastSongKey = songKey;
    app.trimZoomed = false;
    updateTrimZoomButtons();
  }

  if (!keepSelection || !result?.steps?.length) {
    app.selectedSlot = -1;
    app.selectedLane = "primary";
    app.scrollX = 0;
  } else {
    app.selectedSlot = Math.max(-1, Math.min(app.selectedSlot, result.steps.length - 1));
    if (result.layout_mode !== "dual") app.selectedLane = "primary";
  }

  app.syncingUI = true;
  try {
    if (song) {
      const fullInfo = `${song.name} · 原速 ${song.primary_bpm.toFixed(1)} BPM · ${song.duration_sec.toFixed(1)}s (${Math.round(song.total_bars)}小节)`;
      const shortInfo = `${song.name} · ${Math.round(song.primary_bpm)} BPM`;
      $("songInfoPill").textContent = shortInfo;
      $("songInfoPill").title = fullInfo;

      // Track dropdown
      const selT = $("selTrack");
      selT.innerHTML = `<option value="">全部旋律轨</option>`;
      for (const t of song.tracks) {
        const opt = document.createElement("option");
        opt.value = String(t.index);
        opt.textContent = t.label;
        selT.appendChild(opt);
      }
      selT.value = config.track_index == null ? "" : String(config.track_index);

      // Clip inputs
      const endSec = config.clip_end_sec ?? song.duration_sec;
      $("inpStartSec").max = song.duration_sec.toFixed(2);
      $("inpEndSec").max = song.duration_sec.toFixed(2);
      $("inpStartSec").value = config.clip_start_sec.toFixed(2);
      $("inpEndSec").value = endSec.toFixed(2);
      $("inpStartBar").value = secToBar(config.clip_start_sec).toFixed(1);
      $("inpEndBar").value = secToBar(endSec).toFixed(1);
    }

    $("chkTrimSilence").checked = config.trim_leading_silence;
    $("btnWalk").classList.toggle("active", config.speed_mode !== "run");
    $("btnRun").classList.toggle("active", config.speed_mode === "run");
    $("chkHalfGrid").checked = config.allow_half_grid;
    $("chkAutoTpb").checked = config.auto_tiles_per_beat;
    populateTpbSelect(config.allow_half_grid, result ? result.effective_tiles_per_beat : config.tiles_per_beat);
    $("selTpb").disabled = config.auto_tiles_per_beat;

    $("chkAutoTranspose").checked = config.auto_transpose;
    $("inpTranspose").value = String(result ? result.effective_transpose : config.manual_transpose);
    $("inpTranspose").disabled = config.auto_transpose;
    $("selChordPolicy").value = config.chord_policy;
    $("inpMinVel").value = String(config.min_melody_velocity);
    $("chkFilterAccomp").checked = config.filter_accompaniment;
    $("chkFilterAccomp").disabled = config.chord_policy !== "smart_melody";
    $("chkFilterLeap").checked = !!config.filter_leap_accompaniment;
    $("selOctave").value = config.octave_policy;
    $("selAccidental").value = config.accidental_policy;
    $("selCollision").value = config.collision_policy;
    updatePitchBandUI();

    const isDual = config.layout_mode === "dual";
    $("btnSingle").classList.toggle("active", !isDual);
    $("btnDual").classList.toggle("active", isDual);
    $("dualBar").classList.toggle("hidden", !isDual);
    $("chkDualBlackSim").checked = config.dual_black_key_sim;
    $("selDualHarmony").value = config.dual_harmony_policy;

    $("btnUndo").disabled = !can_undo;
    $("btnRedo").disabled = !can_redo;
    $("btnResetEdits").classList.toggle("hidden", manual_edit_count === 0);
    $("btnPlayVocals").classList.toggle("hidden", !newState.has_isolated_vocals);

    if (result) {
      const diffPct = (result.tempo_ratio - 1) * 100;
      const desc = Math.abs(diffPct) < 1.5 ? "原速" : (diffPct > 0 ? `+${diffPct.toFixed(0)}%` : `${diffPct.toFixed(0)}%`);
      $("tempoBadge").textContent = `${result.effective_bpm.toFixed(1)} BPM (${result.tempo_ratio.toFixed(2)}x · ${desc})`;
      $("rhythmSummary").textContent = `耗时 ${result.estimated_duration_sec.toFixed(1)}s`;

      const exactPct = Math.round(result.stats.exact_ratio * 100);
      const fitEl = $("fitBadge");
      fitEl.textContent = `直击 ${exactPct}%`;
      fitEl.className = `pill ${exactPct >= 75 ? "pill-success" : "pill-warn"}`;

      const hints = [`推荐 ${result.suggested_transpose >= 0 ? "+" : ""}${result.suggested_transpose}`];
      if (result.stats.filtered_pitch_band_count) hints.push(`框滤 ${result.stats.filtered_pitch_band_count}`);
      if (result.stats.filtered_leap_count) hints.push(`滤大跳 ${result.stats.filtered_leap_count}`);
      if (result.stats.filtered_low_vel_count) hints.push(`滤低响 ${result.stats.filtered_low_vel_count}`);
      if (result.stats.filtered_accomp_count) hints.push(`滤伴奏 ${result.stats.filtered_accomp_count}`);
      if (result.stats.folded_count) hints.push(`折叠 ${result.stats.folded_count}`);
      if (result.stats.black_key_sim_steps) hints.push(`黑键模拟 ${result.stats.black_key_sim_steps}`);
      $("transposeHint").textContent = hints.join(" · ");

      $("velRangeHint").textContent = result.stats.vel_max > 0 ? `力度 ${result.stats.vel_min}~${result.stats.vel_max}` : "";

      const lenStr = fmtGrid(result.stats.total_length_tiles);
      const editTag = manual_edit_count > 0 ? ` · 微调 ${manual_edit_count}` : "";
      if (isDual) {
        $("roadStatsPill").textContent =
          `${lenStr} 格 · ${result.stats.placed_tiles} 砖 · 双音 ${result.stats.dyad_steps}${editTag}`;
        const melodicCnt = (song?.tracks || []).filter((t) => !t.is_percussion).length;
        $("dualTip").textContent =
          melodicCnt > 1 && config.track_index != null && result.stats.harmony_dyad_steps === 0
            ? "提示：选「全部旋律轨」可把伴奏排入副排"
            : "沿橙色接缝直行 · ↑/↓ 切排";
      } else {
        $("roadStatsPill").textContent = `${lenStr} 格 · ${result.stats.placed_tiles} 砖${editTag}`;
      }

      const colPill = $("collisionPill");
      if (result.stats.collision_count > 0 && manual_edit_count === 0) {
        colPill.textContent = `碰撞 ${result.stats.collision_count}`;
        colPill.title = "同格碰撞，调大每拍格数或切跑步可缓解";
        colPill.classList.remove("hidden");
      } else {
        colPill.classList.add("hidden");
      }

      renderTilePads(newState.tile_specs, result.stats.tile_counts);
    }
  } finally {
    app.syncingUI = false;
  }

  updateSelectionHint();
  updateTransportUI();
  renderAllCanvases();
}

function renderTilePads(specs, counts) {
  const wrap = $("tilePads");
  wrap.innerHTML = "";
  specs.forEach((spec, i) => {
    const [primary] = tileLabels(i);
    const btn = document.createElement("button");
    btn.className = "tile-pad-btn";
    btn.style.background = spec.color_hex;
    btn.style.color = spec.text_hex;
    btn.style.borderColor = spec.border_hex;
    btn.textContent = `${primary} ×${counts[i] || 0}`;
    btn.title = `点击试听 ${spec.solfege}（${spec.jianpu} / ${spec.note_name}），快捷键 [${i + 1}]`;
    btn.addEventListener("click", () => auditionTiles([i]));
    wrap.appendChild(btn);
  });
}

function updateSelectionHint() {
  const res = app.state?.result;
  if (app.selectedSlot < 0 || !res) {
    $("editHint").textContent = "";
    return;
  }
  const pos = fmtGrid(app.selectedSlot * res.grid_unit);
  const lane = app.selectedLane === "secondary" ? "副排" : "主排";
  $("editHint").textContent = `已选 ${pos}格 (${lane})`;
}

function readConfigFromUI() {
  const trackVal = $("selTrack").value;
  const curCfg = app.state?.config;
  return {
    track_index: trackVal === "" ? null : Number(trackVal),
    clip_start_sec: Number($("inpStartSec").value) || 0,
    clip_end_sec: Number($("inpEndSec").value) || null,
    trim_leading_silence: $("chkTrimSilence").checked,
    pitch_min: curCfg?.pitch_min ?? null,
    pitch_max: curCfg?.pitch_max ?? null,
    speed_mode: $("btnRun").classList.contains("active") ? "run" : "walk",
    allow_half_grid: $("chkHalfGrid").checked,
    auto_tiles_per_beat: $("chkAutoTpb").checked,
    tiles_per_beat: Number($("selTpb").value) || 2.5,
    layout_mode: $("btnDual").classList.contains("active") ? "dual" : "single",
    dual_black_key_sim: $("chkDualBlackSim").checked,
    dual_harmony_policy: $("selDualHarmony").value,
    auto_transpose: $("chkAutoTranspose").checked,
    manual_transpose: Number($("inpTranspose").value) || 0,
    chord_policy: $("selChordPolicy").value,
    min_melody_velocity: Number($("inpMinVel").value) || 0,
    filter_accompaniment: $("chkFilterAccomp").checked,
    filter_leap_accompaniment: $("chkFilterLeap").checked,
    octave_policy: $("selOctave").value,
    accidental_policy: $("selAccidental").value,
    collision_policy: $("selCollision").value,
  };
}

async function syncConfig(overrides = {}) {
  if (app.syncingUI || !app.state?.song) return;
  stopPlayback(true);
  const config = { ...readConfigFromUI(), ...overrides };
  try {
    const next = await invoke("update_config", { config });
    applyState(next, false);
  } catch (e) {
    showToast(`转换失败: ${e}`);
  }
}

// ======================================================================
// HiDPI Canvas Utilities
// ======================================================================
function setupHiDPI(canvas) {
  const dpr = window.devicePixelRatio || 1;
  const w = Math.max(10, Math.round(canvas.clientWidth));
  const h = Math.max(10, Math.round(canvas.clientHeight));
  const bw = Math.round(w * dpr);
  const bh = Math.round(h * dpr);
  if (canvas.width !== bw || canvas.height !== bh) {
    canvas.width = bw;
    canvas.height = bh;
  }
  const ctx = canvas.getContext("2d");
  ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
  return { ctx, w, h };
}

function drawRoundRect(ctx, x, y, w, h, r) {
  ctx.beginPath();
  ctx.roundRect(x, y, w, h, r);
}

// ======================================================================
// 1. 2D Piano-Roll Time & Pitch-Band Trimmer Canvas (with Zoom & Expand)
// ======================================================================
const TRIM_L = 36;
const TRIM_R = 14;
const TRIM_TOP = 20;
const TRIM_BOT = 10;

function getTrimmerViewRange() {
  const dur = Math.max(0.001, app.state?.song?.duration_sec || 1);
  if (app.trimZoomed && app.trimViewEnd > app.trimViewStart + 0.1) {
    return {
      vStart: Math.max(0, Math.min(dur - 0.1, app.trimViewStart)),
      vEnd: Math.max(0.1, Math.min(dur, app.trimViewEnd)),
    };
  }
  return { vStart: 0, vEnd: dur };
}

function getTrimmerPitchBounds() {
  const notes = app.state?.song?.piano_notes || [];
  const { vStart, vEnd } = getTrimmerViewRange();
  let minP = 48, maxP = 84;
  if (notes.length) {
    // When zoomed to selection, focus pitch bounds on visible notes (+ current pitch band) for crisp vertical clarity!
    const visible = app.trimZoomed
      ? notes.filter((n) => n.end_sec >= vStart && n.start_sec <= vEnd)
      : notes;
    const src = visible.length ? visible : notes;
    minP = Infinity; maxP = -Infinity;
    for (const n of src) {
      if (n.pitch < minP) minP = n.pitch;
      if (n.pitch > maxP) maxP = n.pitch;
    }
    const cfg = app.state?.config;
    if (cfg?.pitch_min != null) minP = Math.min(minP, cfg.pitch_min);
    if (cfg?.pitch_max != null) maxP = Math.max(maxP, cfg.pitch_max);
    if (maxP - minP < 14) { minP -= 4; maxP += 4; }
    minP = Math.max(0, minP - 2);
    maxP = Math.min(127, maxP + 2);
  }
  return { minP, maxP };
}

function updatePitchBandUI() {
  const cfg = app.state?.config;
  const pill = $("pitchBandPill");
  const resetBtn = $("btnResetPitchBand");
  const nudgeGrp = $("pitchNudgeGroup");
  if (!cfg || (cfg.pitch_min == null && cfg.pitch_max == null)) {
    pill.textContent = "全音域";
    pill.className = "pill pill-info";
    resetBtn.classList.add("hidden");
    nudgeGrp.classList.add("hidden");
    return;
  }
  const { minP, maxP } = getTrimmerPitchBounds();
  const lo = cfg.pitch_min ?? minP;
  const hi = cfg.pitch_max ?? maxP;
  const span = Math.max(0, hi - lo);
  if (span <= 12) {
    pill.textContent = `${midiName(lo)} ~ ${midiName(hi)} (${span}半音 ✓)`;
    pill.className = "pill pill-success";
  } else {
    pill.textContent = `${midiName(lo)} ~ ${midiName(hi)} (${span}半音)`;
    pill.className = "pill pill-warn";
  }
  resetBtn.classList.remove("hidden");
  nudgeGrp.classList.remove("hidden");
}

function updateTrimZoomButtons() {
  $("btnTrimZoom").classList.toggle("btn-toggle-active", app.trimZoomed);
  $("btnTrimZoom").textContent = app.trimZoomed ? "🔍 恢复全曲" : "🔍 聚焦片段";
  $("btnTrimExpand").classList.toggle("btn-toggle-active", app.trimExpanded);
  $("btnTrimExpand").textContent = app.trimExpanded ? "⤡ 收起" : "⤢ 展开";
  $("trimmerWrap").classList.toggle("expanded", app.trimExpanded);
  if ($("chkSettingsExpandTrim")) $("chkSettingsExpandTrim").checked = app.trimExpanded;
}

function focusTrimmerOnClip() {
  const song = app.state?.song;
  if (!song) return;
  const dur = Math.max(0.5, song.duration_sec);
  const clipS = app.state.config.clip_start_sec;
  const clipE = app.state.config.clip_end_sec ?? dur;
  const span = Math.max(2.0, clipE - clipS);
  const margin = Math.max(2.0, span * 0.18);
  app.trimViewStart = Math.max(0, clipS - margin);
  app.trimViewEnd = Math.min(dur, clipE + margin);
  if (app.trimViewEnd - app.trimViewStart >= dur * 0.94) {
    app.trimZoomed = false;
    app.trimViewStart = 0;
    app.trimViewEnd = dur;
  }
}

function trimSecToX(sec, w) {
  const { vStart, vEnd } = getTrimmerViewRange();
  const span = Math.max(0.001, vEnd - vStart);
  return TRIM_L + ((sec - vStart) / span) * (w - TRIM_L - TRIM_R);
}

function trimXToSec(x, w) {
  const { vStart, vEnd } = getTrimmerViewRange();
  const ratio = Math.max(0, Math.min(1, (x - TRIM_L) / Math.max(1, w - TRIM_L - TRIM_R)));
  return vStart + ratio * (vEnd - vStart);
}

function trimPitchToY(pitch, h, bounds) {
  const trackH = Math.max(10, h - TRIM_TOP - TRIM_BOT);
  const span = Math.max(1, bounds.maxP - bounds.minP);
  const ratio = (pitch - bounds.minP) / span;
  return TRIM_TOP + 6 + (1 - Math.max(0, Math.min(1, ratio))) * (trackH - 12);
}

function trimYToPitch(y, h, bounds) {
  const trackH = Math.max(10, h - TRIM_TOP - TRIM_BOT);
  const span = Math.max(1, bounds.maxP - bounds.minP);
  const ratio = 1 - (y - (TRIM_TOP + 6)) / Math.max(1, trackH - 12);
  return Math.round(Math.max(bounds.minP, Math.min(bounds.maxP, bounds.minP + ratio * span)));
}

function renderTrimmer() {
  const canvas = $("trimmerCanvas");
  const { ctx, w, h } = setupHiDPI(canvas);
  const dark = document.documentElement.getAttribute("data-theme") === "dark";

  ctx.clearRect(0, 0, w, h);
  ctx.fillStyle = getCss("--canvas-bg");
  ctx.fillRect(0, 0, w, h);

  const song = app.state?.song;
  if (!song) return;

  const trackW = w - TRIM_L - TRIM_R;
  const trackH = h - TRIM_TOP - TRIM_BOT;
  const cfg = app.state.config;
  const clipS = cfg.clip_start_sec;
  const clipE = cfg.clip_end_sec ?? song.duration_sec;
  const { vStart, vEnd } = getTrimmerViewRange();
  const bounds = getTrimmerPitchBounds();
  const hasPitchBand = cfg.pitch_min != null || cfg.pitch_max != null;
  const pLo = cfg.pitch_min ?? bounds.minP;
  const pHi = cfg.pitch_max ?? bounds.maxP;
  const inOneOctave = hasPitchBand && (pHi - pLo) <= 12;

  // Alternating subtle octave bands & horizontal C-note guides for crystal-clear pitch reading
  ctx.save();
  ctx.beginPath();
  ctx.rect(TRIM_L, TRIM_TOP, trackW, trackH);
  ctx.clip();
  const firstBandC = Math.floor(bounds.minP / 12) * 12;
  for (let cp = firstBandC; cp <= bounds.maxP; cp += 12) {
    const octIdx = Math.floor(cp / 12);
    if (octIdx % 2 === 0) {
      const yTop = trimPitchToY(Math.min(bounds.maxP, cp + 12), h, bounds);
      const yBot = trimPitchToY(Math.max(bounds.minP, cp), h, bounds);
      ctx.fillStyle = dark ? "rgba(148, 163, 184, 0.045)" : "rgba(15, 23, 42, 0.028)";
      ctx.fillRect(TRIM_L, yTop, trackW, Math.max(0, yBot - yTop));
    }
  }
  ctx.restore();

  ctx.font = "10px Consolas, monospace";
  ctx.textBaseline = "middle";
  ctx.textAlign = "right";
  const firstC = Math.ceil(bounds.minP / 12) * 12;
  for (let cp = firstC; cp <= bounds.maxP; cp += 12) {
    const cy = trimPitchToY(cp, h, bounds);
    ctx.strokeStyle = dark ? "rgba(148,163,184,0.18)" : "rgba(100,116,139,0.22)";
    ctx.lineWidth = 1;
    ctx.beginPath();
    ctx.moveTo(TRIM_L, cy);
    ctx.lineTo(TRIM_L + trackW, cy);
    ctx.stroke();

    ctx.fillStyle = getCss("--text-muted");
    ctx.fillText(midiName(cp), TRIM_L - 4, cy);
  }
  ctx.textAlign = "left";

  // Bar lines inside visible range
  const visibleBars = Math.max(1, song.bar_points.filter((pt) => pt.sec >= vStart && pt.sec <= vEnd).length);
  const pxPerBar = trackW / visibleBars;
  const step = pxPerBar < 10 ? 8 : pxPerBar < 20 ? 4 : pxPerBar < 40 ? 2 : 1;

  ctx.font = "10.5px 'Microsoft YaHei UI', sans-serif";
  for (const pt of song.bar_points) {
    if (pt.sec < vStart - 1e-3 || pt.sec > vEnd + 1e-3) continue;
    if ((pt.bar - 1) % step !== 0) continue;
    const bx = trimSecToX(pt.sec, w);
    ctx.strokeStyle = dark ? "rgba(148,163,184,0.11)" : "rgba(100,116,139,0.17)";
    ctx.lineWidth = 1;
    ctx.beginPath();
    ctx.moveTo(bx, TRIM_TOP);
    ctx.lineTo(bx, TRIM_TOP + trackH);
    ctx.stroke();

    ctx.fillStyle = getCss("--text-muted");
    ctx.fillText(`小节${pt.bar}`, bx + 2, 10);
  }

  // Notes (clipped cleanly to piano-roll area, brighter & thicker for clarity)
  const notes = song.piano_notes || [];
  const span = Math.max(1, bounds.maxP - bounds.minP);
  const nh = Math.max(2.8, Math.min(7.5, (trackH - 12) / Math.max(12, span * 0.92)));
  const activeColor = inOneOctave ? "#0ea472" : "#3b6ef5";
  const dimNoteColor = dark ? "rgba(148,163,184,0.28)" : "rgba(100,116,139,0.34)";

  ctx.save();
  ctx.beginPath();
  ctx.rect(TRIM_L, TRIM_TOP, trackW, trackH);
  ctx.clip();
  for (const n of notes) {
    if (n.end_sec < vStart || n.start_sec > vEnd) continue;
    const x1 = trimSecToX(n.start_sec, w);
    const x2 = trimSecToX(n.end_sec, w);
    const ny = trimPitchToY(n.pitch, h, bounds) - nh * 0.5;
    const inTime = n.start_sec >= clipS - 1e-3 && n.start_sec <= clipE + 1e-3;
    const inPitch = !hasPitchBand || (n.pitch >= pLo && n.pitch <= pHi);
    ctx.fillStyle = (inTime && inPitch) ? activeColor : dimNoteColor;
    drawRoundRect(ctx, x1, ny, Math.max(2.6, x2 - x1), nh, 1.3);
    ctx.fill();
  }

  // 2D Selection Box coordinates (clamped to viewport)
  const rawLx = trimSecToX(clipS, w);
  const rawRx = trimSecToX(clipE, w);
  const lx = Math.max(TRIM_L, Math.min(TRIM_L + trackW, rawLx));
  const rx = Math.max(TRIM_L, Math.min(TRIM_L + trackW, rawRx));
  const ty = hasPitchBand ? Math.max(TRIM_TOP, trimPitchToY(pHi, h, bounds) - nh * 0.55) : TRIM_TOP;
  const by = hasPitchBand ? Math.min(TRIM_TOP + trackH, trimPitchToY(pLo, h, bounds) + nh * 0.55) : (TRIM_TOP + trackH);
  const boxW = Math.max(4, rx - lx);
  const boxH = Math.max(8, by - ty);

  // Dim outside all 4 sides
  ctx.fillStyle = dark ? "rgba(4, 8, 18, 0.58)" : "rgba(15, 23, 42, 0.14)";
  if (lx > TRIM_L) ctx.fillRect(TRIM_L, TRIM_TOP, lx - TRIM_L, trackH);
  if (rx < TRIM_L + trackW) ctx.fillRect(rx, TRIM_TOP, TRIM_L + trackW - rx, trackH);
  if (ty > TRIM_TOP) ctx.fillRect(lx, TRIM_TOP, boxW, ty - TRIM_TOP);
  if (by < TRIM_TOP + trackH) ctx.fillRect(lx, by, boxW, (TRIM_TOP + trackH) - by);
  ctx.restore();

  // Selected 2D frame (drawn outside clip so exterior resize handles are always crisp & easy to grab!)
  const strokeCol = inOneOctave ? "#10b981" : "#4f7cff";
  ctx.fillStyle = inOneOctave ? "rgba(16, 185, 129, 0.11)" : "rgba(79, 124, 255, 0.09)";
  ctx.fillRect(lx, ty, boxW, boxH);
  ctx.strokeStyle = strokeCol;
  ctx.lineWidth = 2;
  ctx.strokeRect(lx, ty, boxW, boxH);

  // Exterior Left & Right time handles (sit on the outside edge so interior stays 100% draggable!)
  const hh = Math.max(12, Math.min(boxH, 30));
  const hMidY = ty + (boxH - hh) / 2;
  if (rawLx >= TRIM_L - 2 && rawLx <= TRIM_L + trackW + 2) {
    ctx.fillStyle = strokeCol;
    drawRoundRect(ctx, lx - 6, hMidY, 7, hh, 3);
    ctx.fill();
    ctx.strokeStyle = "#ffffff";
    ctx.lineWidth = 1;
    ctx.stroke();
  }
  if (rawRx >= TRIM_L - 2 && rawRx <= TRIM_L + trackW + 2) {
    ctx.fillStyle = strokeCol;
    drawRoundRect(ctx, rx - 1, hMidY, 7, hh, 3);
    ctx.fill();
    ctx.strokeStyle = "#ffffff";
    ctx.lineWidth = 1;
    ctx.stroke();
  }

  // Exterior Top & Bottom pitch-band handles (sit OUTSIDE top/bottom so even a 12px-tall 1-octave box can be grabbed cleanly in the middle!)
  const gripW = Math.max(24, Math.min(boxW - 12, 54));
  const cx = lx + boxW / 2;
  ctx.fillStyle = strokeCol;
  drawRoundRect(ctx, cx - gripW / 2, ty - 6, gripW, 6, 3);
  ctx.fill();
  ctx.strokeStyle = "#ffffff";
  ctx.lineWidth = 1;
  ctx.stroke();

  ctx.fillStyle = strokeCol;
  drawRoundRect(ctx, cx - gripW / 2, by, gripW, 6, 3);
  ctx.fill();
  ctx.strokeStyle = "#ffffff";
  ctx.lineWidth = 1;
  ctx.stroke();

  // Crisp pitch tags beside the top/bottom edges when pitch band is active
  if (hasPitchBand) {
    ctx.font = "bold 10px Consolas, monospace";
    ctx.textBaseline = "middle";
    const lblX = Math.min(TRIM_L + trackW - 34, lx + 6);
    ctx.fillStyle = strokeCol;
    ctx.fillText(midiName(pHi), lblX, Math.max(TRIM_TOP + 6, ty - 8));
    ctx.fillText(midiName(pLo), lblX, Math.min(h - 6, by + 9));
  }

  // Playhead
  if (app.playheadSongSec != null && app.playheadSongSec >= vStart && app.playheadSongSec <= vEnd) {
    const px = trimSecToX(app.playheadSongSec, w);
    ctx.strokeStyle = "#f43f5e";
    ctx.lineWidth = 2;
    ctx.beginPath();
    ctx.moveTo(px, TRIM_TOP - 3);
    ctx.lineTo(px, TRIM_TOP + trackH + 2);
    ctx.stroke();
    ctx.fillStyle = "#f43f5e";
    ctx.beginPath();
    ctx.arc(px, TRIM_TOP - 3, 4, 0, Math.PI * 2);
    ctx.fill();
  }
}

// ======================================================================
// 2. Half-Grid Single / Dual Runway Canvas (60fps)
// ======================================================================
function runwayMetrics(h) {
  const res = app.state?.result;
  const dual = res?.layout_mode === "dual";
  const padL = dual ? 54 : 24;
  const rulerH = 28;
  const gapBadgeH = 22;
  const size = app.cellSize;
  const cellGap = Math.max(3, Math.floor(size / 10));
  const stride = size + cellGap;
  const seamGap = 12;
  const roadTotalH = dual ? size * 2 + seamGap : size;
  const availY = Math.max(0, h - rulerH - gapBadgeH - roadTotalH - 28);
  const roadY = rulerH + gapBadgeH + Math.min(20, Math.max(8, availY * 0.35));
  const row2Y = roadY + size + seamGap;
  const totalTiles = res?.stats?.total_length_tiles || 0;
  const contentW = padL + 48 + Math.max(1, Math.ceil(totalTiles) + 2) * stride;
  return { dual, padL, rulerH, gapBadgeH, size, cellGap, stride, seamGap, roadY, row2Y, roadTotalH, totalTiles, contentW };
}

function clampScrollX() {
  const vpW = $("runwayViewport").clientWidth || 800;
  const m = runwayMetrics($("runwayViewport").clientHeight || 220);
  const maxScroll = Math.max(0, m.contentW - vpW);
  app.scrollX = Math.max(0, Math.min(app.scrollX, maxScroll));
  return { maxScroll, vpW, m };
}

function autoScrollToPosTiles(posTiles, gentle = false) {
  const { maxScroll, vpW, m } = clampScrollX();
  if (maxScroll <= 0) return;
  const targetX = m.padL + posTiles * m.stride + m.size * 0.5;
  if (gentle) {
    if (targetX > app.scrollX + vpW * 0.72 || targetX < app.scrollX + vpW * 0.16) {
      app.scrollX = Math.max(0, Math.min(maxScroll, targetX - vpW * 0.30));
    }
  } else {
    app.scrollX = Math.max(0, Math.min(maxScroll, targetX - vpW * 0.45));
  }
}

function renderRunway() {
  const canvas = $("runwayCanvas");
  const { ctx, w, h } = setupHiDPI(canvas);
  const dark = document.documentElement.getAttribute("data-theme") === "dark";
  ctx.clearRect(0, 0, w, h);
  ctx.fillStyle = getCss("--canvas-bg");
  ctx.fillRect(0, 0, w, h);

  const res = app.state?.result;
  if (!res || !res.steps || res.steps.length === 0) {
    ctx.fillStyle = getCss("--text-muted");
    ctx.font = "13px 'Microsoft YaHei UI', sans-serif";
    ctx.textAlign = "center";
    ctx.textBaseline = "middle";
    ctx.fillText("暂无可显示的地砖，请加载 MIDI、调整剪辑区间或调低「最低响度」", w / 2, h / 2);
    return;
  }

  const { m } = clampScrollX();
  const { dual, padL, rulerH, size, cellGap, stride, seamGap, roadY, row2Y, roadTotalH, totalTiles } = m;
  const unit = res.grid_unit;
  const halfMode = unit < 0.75;
  const nFull = Math.max(1, Math.ceil(totalTiles));
  const sx = app.scrollX;
  const posToX = (pos) => padL + pos * stride - sx;

  // Pathway backdrop
  const roadLeft = padL - 10 - sx;
  const roadW = nFull * stride - cellGap + 20;
  ctx.fillStyle = getCss("--road-bg");
  ctx.strokeStyle = getCss("--road-border");
  ctx.lineWidth = 1.2;
  drawRoundRect(ctx, roadLeft, roadY - 8, roadW, roadTotalH + 16, 12);
  ctx.fill();
  ctx.stroke();

  // Golden seam walking line
  if (dual) {
    const seamY = roadY + size + seamGap * 0.5;
    ctx.save();
    ctx.strokeStyle = "#f59e0b";
    ctx.lineWidth = 1.6;
    ctx.setLineDash([6, 4]);
    ctx.beginPath();
    ctx.moveTo(Math.max(roadLeft + 6, 0), seamY);
    ctx.lineTo(Math.min(roadLeft + roadW - 6, w), seamY);
    ctx.stroke();
    ctx.restore();
  }

  // Ruler line
  ctx.strokeStyle = getCss("--border");
  ctx.lineWidth = 1;
  ctx.beginPath();
  ctx.moveTo(0, rulerH);
  ctx.lineTo(w, rulerH);
  ctx.stroke();

  const firstTile = Math.max(0, Math.floor((sx - padL) / stride) - 2);
  const lastTile = Math.min(nFull - 1, Math.ceil((sx + w - padL) / stride) + 2);
  const labelStep = stride >= 42 ? 1 : stride >= 24 ? 2 : 5;

  // 1. Ruler ticks & background full-tile squares
  ctx.textAlign = "center";
  ctx.textBaseline = "middle";
  for (let k = firstTile; k <= lastTile + 1; k++) {
    const tx = posToX(k);
    const is20 = k > 0 && k % 20 === 0;
    const is10 = k > 0 && k % 10 === 0;
    const is5 = k > 0 && k % 5 === 0;

    const tickH = is20 ? 11 : is10 ? 9 : is5 ? 6 : 4;
    ctx.strokeStyle = is20 ? "#f59e0b" : is10 ? "#60a5fa" : (dark ? "rgba(148,163,184,0.34)" : "#b4bfce");
    ctx.lineWidth = is20 ? 1.8 : is10 ? 1.4 : 1;
    ctx.beginPath();
    ctx.moveTo(tx, rulerH - tickH);
    ctx.lineTo(tx, rulerH);
    ctx.stroke();

    if (k === 0 || is10 || is5 || k % labelStep === 0) {
      ctx.font = (is10 || is20) ? "bold 11px Consolas, monospace" : "10.5px Consolas, monospace";
      ctx.fillStyle = is20 ? "#f59e0b" : is10 ? "#60a5fa" : getCss("--text-muted");
      ctx.fillText(String(k), tx, 11);
    }

    if (halfMode && k <= lastTile) {
      const hx = tx + stride * 0.5;
      ctx.strokeStyle = dark ? "rgba(148,163,184,0.18)" : "#d4dde9";
      ctx.lineWidth = 1;
      ctx.beginPath();
      ctx.moveTo(hx, rulerH - 3);
      ctx.lineTo(hx, rulerH);
      ctx.stroke();
    }

    if (k <= lastTile) {
      drawEmptyBox(ctx, tx, roadY, size, halfMode, false, dark);
      if (dual) drawEmptyBox(ctx, tx, row2Y, size, halfMode, true, dark);

      if (k === 0 || k % 10 === 0) {
        const secVal = k / Math.max(0.1, res.effective_tiles_per_sec);
        ctx.font = "10px Consolas, monospace";
        ctx.fillStyle = getCss("--text-muted");
        ctx.fillText(`${secVal.toFixed(1)}s`, tx + size * 0.5, roadY + roadTotalH + 17);
      }
    }
  }

  // 2. Active steps & Gap badges
  const activeSteps = res.steps.filter((s) => s.primary || s.secondary);
  let prevEnd = 0;
  for (const step of activeSteps) {
    const pos = step.cell_index * unit;
    const gap = pos - prevEnd;
    if (gap >= 0.45) {
      const x1 = posToX(prevEnd);
      const x2 = posToX(pos);
      if (x2 >= -40 && x1 <= w + 40) {
        drawGapBadge(ctx, x1, x2, rulerH + 3, gap, dark);
      }
    }
    prevEnd = pos + 1.0;
  }

  // 3. Placed music tiles
  for (const step of activeSteps) {
    const pos = step.cell_index * unit;
    const x = posToX(pos);
    if (x + size < -16 || x > w + 16) continue;

    const isActive = app.playheadPosTiles != null && pos <= app.playheadPosTiles && app.playheadPosTiles < pos + 1.0;
    const isHover = step.cell_index === app.hoverSlot;
    const isDyad = !!(step.primary && step.secondary);
    const isBkDyad = isDyad && step.primary.is_black_key_sim && step.secondary.is_black_key_sim;

    if (dual && isDyad) {
      const cx = x + size * 0.5;
      ctx.fillStyle = isBkDyad ? "#f59e0b" : "#6366f1";
      drawRoundRect(ctx, cx - 6, roadY + size - 3, 12, seamGap + 6, 4);
      ctx.fill();
    }

    if (step.primary) drawMusicTile(ctx, x, roadY, size, step.primary, isActive, isHover);
    if (dual && step.secondary) drawMusicTile(ctx, x, row2Y, size, step.secondary, isActive, isHover);

    if (dual && isDyad) {
      const cx = x + size * 0.5;
      const sy = roadY + size + seamGap * 0.5;
      ctx.fillStyle = isBkDyad ? "#d97706" : "#4f46e5";
      ctx.strokeStyle = "#ffffff";
      ctx.lineWidth = 1.2;
      drawRoundRect(ctx, cx - 10, sy - 7, 20, 14, 6);
      ctx.fill();
      ctx.stroke();
      ctx.fillStyle = "#ffffff";
      ctx.font = "bold 9px 'Microsoft YaHei UI', sans-serif";
      ctx.fillText(isBkDyad ? "♯" : "双", cx, sy + 0.5);
    }
  }

  // 4. Selection Focus Ring
  if (app.selectedSlot >= 0) {
    const selPos = app.selectedSlot * unit;
    const sxPos = posToX(selPos);
    const syPos = (dual && app.selectedLane === "secondary") ? row2Y : roadY;
    ctx.strokeStyle = "#4f7cff";
    ctx.fillStyle = "rgba(79, 124, 255, 0.18)";
    ctx.lineWidth = 2.6;
    drawRoundRect(ctx, sxPos - 3, syPos - 3, size + 6, size + 6, 11);
    ctx.fill();
    ctx.stroke();
  }

  // 5. Playhead Cursor
  if (app.playheadPosTiles != null && app.playheadPosTiles >= 0 && app.playheadPosTiles <= totalTiles + 0.5) {
    const px = posToX(app.playheadPosTiles) + size * 0.15;
    ctx.strokeStyle = "#f43f5e";
    ctx.lineWidth = 2.4;
    ctx.beginPath();
    ctx.moveTo(px, rulerH - 4);
    ctx.lineTo(px, roadY + roadTotalH + 10);
    ctx.stroke();

    const my = dual ? (roadY + size + seamGap * 0.5) : (roadY - 9);
    ctx.fillStyle = "#f43f5e";
    ctx.strokeStyle = "#ffffff";
    ctx.lineWidth = 1.5;
    ctx.beginPath();
    ctx.arc(px, my, 6, 0, Math.PI * 2);
    ctx.fill();
    ctx.stroke();
  }

  // Sticky left lane labels in dual mode
  if (dual) {
    ctx.fillStyle = getCss("--canvas-bg");
    ctx.fillRect(0, rulerH + 1, padL - 12, h - rulerH);
    ctx.font = "bold 11.5px 'Microsoft YaHei UI', sans-serif";
    ctx.fillStyle = getCss("--text");
    ctx.fillText("主排", (padL - 12) / 2, roadY + size / 2);
    ctx.fillStyle = getCss("--text-muted");
    ctx.fillText("副排", (padL - 12) / 2, row2Y + size / 2);
  }
}

function drawEmptyBox(ctx, x, y, size, halfMode, subtle, dark) {
  ctx.save();
  ctx.fillStyle = subtle ? (dark ? "rgba(255,255,255,0.02)" : "#f9fbfd") : getCss("--empty-fill");
  ctx.strokeStyle = getCss("--empty-border");
  ctx.lineWidth = 1;
  ctx.setLineDash([3, 3]);
  drawRoundRect(ctx, x, y, size, size, 8);
  ctx.fill();
  ctx.stroke();
  ctx.restore();

  if (halfMode) {
    ctx.save();
    ctx.strokeStyle = dark ? "rgba(148,163,184,0.12)" : "#e5ecf5";
    ctx.lineWidth = 1;
    ctx.setLineDash([2, 3]);
    ctx.beginPath();
    ctx.moveTo(x + size * 0.5, y + 5);
    ctx.lineTo(x + size * 0.5, y + size - 5);
    ctx.stroke();
    ctx.restore();
  } else {
    ctx.fillStyle = dark ? "rgba(148,163,184,0.22)" : "#cbd5e1";
    ctx.beginPath();
    ctx.arc(x + size * 0.5, y + size * 0.5, 1.9, 0, Math.PI * 2);
    ctx.fill();
  }
}

function drawGapBadge(ctx, x1, x2, y, gap, dark) {
  const cx = (x1 + x2) * 0.5;
  const numStr = fmtGrid(gap);
  const isHalf = Math.abs(gap - Math.round(gap)) > 1e-6;
  const text = (x2 - x1) < 42 ? `空${numStr}` : `空 ${numStr} 格`;
  const bw = Math.max(34, Math.min(Math.max(38, x2 - x1), 58));

  ctx.fillStyle = isHalf ? (dark ? "rgba(245,158,11,0.20)" : "#fffbeb") : (dark ? "rgba(30,41,66,0.9)" : "#ffffff");
  ctx.strokeStyle = isHalf ? "#f59e0b" : getCss("--border-strong");
  ctx.lineWidth = 1;
  drawRoundRect(ctx, cx - bw * 0.5, y, bw, 17, 8);
  ctx.fill();
  ctx.stroke();

  ctx.font = "10.5px 'Microsoft YaHei UI', sans-serif";
  ctx.fillStyle = isHalf ? (dark ? "#fcd34d" : "#b45309") : getCss("--text-muted");
  ctx.fillText(text, cx, y + 9);
}

function drawMusicTile(ctx, x, y, size, placed, isActive, isHover) {
  const spec = app.state.tile_specs[placed.tile_index];
  const pad = isActive ? -2.5 : isHover ? -1 : 0;
  const rx = x + pad, ry = y + pad, rs = size - pad * 2;

  ctx.save();
  if (isActive) {
    ctx.shadowColor = spec.color_hex;
    ctx.shadowBlur = 14;
  } else {
    ctx.shadowColor = "rgba(0,0,0,0.24)";
    ctx.shadowBlur = 5;
    ctx.shadowOffsetY = 2;
  }

  ctx.fillStyle = spec.color_hex;
  ctx.strokeStyle = isActive ? "#ffffff" : spec.border_hex;
  ctx.lineWidth = isActive ? 2.4 : 1.4;
  drawRoundRect(ctx, rx, ry, rs, rs, 9);
  ctx.fill();
  ctx.stroke();
  ctx.restore();

  // Top gloss sheen
  ctx.fillStyle = "rgba(255,255,255,0.22)";
  drawRoundRect(ctx, rx + 3, ry + 2.5, rs - 6, rs * 0.30, 5);
  ctx.fill();

  const [primary, secondary] = tileLabels(placed.tile_index);
  ctx.fillStyle = spec.text_hex;
  ctx.font = `bold ${Math.max(11, Math.round(size * 0.33))}px 'Microsoft YaHei UI', sans-serif`;
  ctx.fillText(primary, rx + rs * 0.5, ry + rs * (size >= 36 ? 0.40 : 0.52));
  if (size >= 36) {
    ctx.font = `${Math.max(9.5, Math.round(size * 0.22))}px 'Microsoft YaHei UI', sans-serif`;
    ctx.globalAlpha = 0.88;
    ctx.fillText(secondary, rx + rs * 0.5, ry + rs * 0.76);
    ctx.globalAlpha = 1;
  }

  // Status dot (green = manual edit, yellow = snapped black key, cyan = octave folded)
  if (placed.is_manual_edit || placed.was_snapped || placed.was_folded || placed.was_clamped) {
    ctx.fillStyle = placed.is_manual_edit ? "#10b981" : placed.was_snapped ? "#fde047" : "#bae6fd";
    ctx.strokeStyle = placed.is_manual_edit ? "#ffffff" : "#1e293b";
    ctx.lineWidth = 1;
    ctx.beginPath();
    ctx.arc(rx + rs - 6, ry + 6, 3.5, 0, Math.PI * 2);
    ctx.fill();
    ctx.stroke();
  }
}

// ======================================================================
// 3. Runway Progress Minimap Canvas
// ======================================================================
function renderMinimap() {
  const canvas = $("minimapCanvas");
  const { ctx, w, h } = setupHiDPI(canvas);
  const dark = document.documentElement.getAttribute("data-theme") === "dark";

  ctx.clearRect(0, 0, w, h);
  ctx.fillStyle = getCss("--road-bg");
  ctx.strokeStyle = getCss("--border-strong");
  ctx.lineWidth = 1;
  drawRoundRect(ctx, 0.5, 2.5, w - 1, h - 5, 6);
  ctx.fill();
  ctx.stroke();

  const res = app.state?.result;
  if (!res || res.stats.total_length_tiles <= 0) {
    $("minimapReadout").textContent = "位置 0/0格 (0%) · 0.0s";
    return;
  }

  const totalTiles = Math.max(1, res.stats.total_length_tiles);
  const unit = res.grid_unit;
  const dual = res.layout_mode === "dual";
  const innerL = 4, innerW = Math.max(1, w - 8);

  // Progress fill
  if (app.playheadPosTiles != null) {
    const progW = Math.max(0, Math.min(1, app.playheadPosTiles / totalTiles)) * innerW;
    ctx.fillStyle = "rgba(16, 185, 129, 0.28)";
    drawRoundRect(ctx, 2, 3.5, progW + 2, h - 7, 5);
    ctx.fill();
  }

  // Tile ticks
  const tickW = Math.max(1.6, Math.min(4.2, (innerW / totalTiles) * 0.78));
  for (const step of res.steps) {
    if (!step.primary && !step.secondary) continue;
    const pos = step.cell_index * unit;
    const tx = innerL + (pos / totalTiles) * innerW;
    if (dual) {
      if (step.primary) {
        ctx.fillStyle = app.state.tile_specs[step.primary.tile_index].color_hex;
        ctx.fillRect(tx, 5, tickW, (h - 10) * 0.44);
      }
      if (step.secondary) {
        ctx.fillStyle = app.state.tile_specs[step.secondary.tile_index].color_hex;
        ctx.fillRect(tx, h * 0.52, tickW, (h - 10) * 0.44);
      }
    } else if (step.primary) {
      ctx.fillStyle = app.state.tile_specs[step.primary.tile_index].color_hex;
      ctx.fillRect(tx, 5.5, tickW, h - 11);
    }
  }

  // Visible viewport box
  const { vpW, m } = clampScrollX();
  const startR = Math.max(0, app.scrollX / Math.max(1, m.contentW));
  const endR = Math.min(1, (app.scrollX + vpW) / Math.max(1, m.contentW));
  const vx1 = startR * w;
  const vw = Math.max(12, (endR - startR) * w);
  ctx.fillStyle = dark ? "rgba(79, 124, 255, 0.22)" : "rgba(63, 107, 232, 0.16)";
  ctx.strokeStyle = "#4f7cff";
  ctx.lineWidth = 1.5;
  drawRoundRect(ctx, vx1, 2.5, vw, h - 5, 5);
  ctx.fill();
  ctx.stroke();

  // Playhead dot
  let curPos = 0;
  if (app.playheadPosTiles != null) {
    const r = Math.max(0, Math.min(1, app.playheadPosTiles / totalTiles));
    const px = r * w;
    ctx.fillStyle = "#f43f5e";
    ctx.strokeStyle = "#ffffff";
    ctx.lineWidth = 1.5;
    ctx.beginPath();
    ctx.arc(px, h / 2, 6, 0, Math.PI * 2);
    ctx.fill();
    ctx.stroke();
    curPos = Math.min(totalTiles, app.playheadPosTiles);
  } else {
    curPos = Math.min(totalTiles, Math.round((startR * totalTiles) / unit) * unit);
  }

  const curSec = curPos / Math.max(0.1, res.effective_tiles_per_sec);
  $("minimapReadout").textContent = `${fmtGrid(curPos)}/${fmtGrid(totalTiles)}格 · ${curSec.toFixed(1)}s`;
}

function renderAllCanvases() {
  renderTrimmer();
  renderRunway();
  renderMinimap();
}

// ======================================================================
// Runway Hit-Testing, Hover Tooltip & Custom Glass Context Menu
// ======================================================================
function hitTestRunway(localX, localY) {
  const res = app.state?.result;
  if (!res) return { slot: -1, lane: "primary", tile: null, inRuler: false, posTiles: 0 };
  const m = runwayMetrics($("runwayViewport").clientHeight || 220);
  const inRuler = localY <= m.rulerH;
  const worldX = localX + app.scrollX;
  const posRaw = (worldX - m.padL) / Math.max(1, m.stride);

  let lane = "primary";
  if (m.dual) {
    const seamY = m.roadY + m.size + m.seamGap * 0.5;
    lane = localY >= seamY ? "secondary" : "primary";
  }

  if (!inRuler) {
    for (const step of res.steps) {
      const tile = lane === "secondary" ? step.secondary : step.primary;
      if (!tile) continue;
      const tx = m.padL + tile.pos_tiles * m.stride;
      if (worldX >= tx - 2 && worldX <= tx + m.size + 2) {
        return { slot: step.cell_index, lane, tile, inRuler: false, posTiles: tile.pos_tiles };
      }
    }
  }

  if (posRaw < -0.25) return { slot: -1, lane, tile: null, inRuler, posTiles: 0 };
  const slot = Math.min(res.steps.length, Math.max(0, Math.round(posRaw / res.grid_unit)));
  return { slot, lane, tile: null, inRuler, posTiles: Math.max(0, posRaw) };
}

function hideTooltip() {
  $("canvasTooltip").classList.add("hidden");
}

function hideContextMenu() {
  $("contextMenu").classList.add("hidden");
}

function showContextMenu(clientX, clientY, slot, lane, tile) {
  const res = app.state?.result;
  if (!res) return;
  const menu = $("contextMenu");
  const posStr = fmtGrid(slot * res.grid_unit);
  const laneStr = lane === "secondary" ? "副排" : "主排";
  const unitStr = res.grid_unit < 0.75 ? "0.5 格" : "1 格";

  menu.innerHTML = "";
  const hdr = document.createElement("div");
  hdr.className = "cm-header";
  hdr.textContent = `位置 ${posStr} 格 · ${laneStr}（快捷键 1~8 放置）`;
  menu.appendChild(hdr);

  const grid = document.createElement("div");
  grid.className = "cm-notes-grid";
  app.state.tile_specs.forEach((spec, idx) => {
    const [pLbl] = tileLabels(idx);
    const b = document.createElement("button");
    b.className = "cm-note-btn";
    b.style.background = spec.color_hex;
    b.style.color = spec.text_hex;
    b.textContent = `${pLbl}(${idx + 1})`;
    b.addEventListener("click", () => { hideContextMenu(); doEditSetTile(slot, lane, idx); });
    grid.appendChild(b);
  });
  menu.appendChild(grid);

  const addSep = () => { const d = document.createElement("div"); d.className = "cm-sep"; menu.appendChild(d); };
  const addItem = (label, kbdTxt, fn) => {
    const b = document.createElement("button");
    b.className = "cm-item";
    b.innerHTML = `<span>${label}</span><span style="opacity:.6;font-size:11px">${kbdTxt}</span>`;
    b.addEventListener("click", () => { hideContextMenu(); fn(); });
    menu.appendChild(b);
  };

  if (tile) {
    addSep();
    addItem("删除该地砖", "Del", () => doEditDeleteTile(slot, lane));
    addItem(`向左微移 ${unitStr}`, "Alt+←", () => doEditNudge(slot, lane, -1));
    addItem(`向右微移 ${unitStr}`, "Alt+→", () => doEditNudge(slot, lane, +1));
  }
  addSep();
  addItem(`插入 ${unitStr} 空步`, "+", () => doEditInsertSpace(slot));
  if (!tile && slot < res.steps.length && !res.steps[slot].primary && !res.steps[slot].secondary) {
    addItem(`删除此处 ${unitStr} 空步`, "-", () => doEditDeleteSpace(slot));
  }
  addSep();
  addItem("从此处开始踩砖试听", "Enter", () => seekOrPlayTilesAtPos(slot * res.grid_unit));

  menu.classList.remove("hidden");
  const mw = menu.offsetWidth, mh = menu.offsetHeight;
  menu.style.left = `${Math.min(window.innerWidth - mw - 10, clientX)}px`;
  menu.style.top = `${Math.min(window.innerHeight - mh - 10, clientY)}px`;
}

// ======================================================================
// Editing Actions (Rust Backend IPC)
// ======================================================================
async function doEditSetTile(slot, lane, tileIdx) {
  stopPlayback(true);
  const resp = await invoke("edit_set_tile_cmd", { slotIdx: slot, lane, tileIdx });
  applyState(resp.state, true);
  if (resp.moved_slot != null) app.selectedSlot = resp.moved_slot;
  app.selectedLane = lane;
  updateSelectionHint();
  renderAllCanvases();
  auditionTiles(resp.audition_tiles);
}

async function doEditDeleteTile(slot, lane) {
  stopPlayback(true);
  const next = await invoke("edit_delete_tile_cmd", { slotIdx: slot, lane });
  applyState(next, true);
  app.selectedSlot = slot;
  app.selectedLane = lane;
  updateSelectionHint();
  renderAllCanvases();
}

async function doEditTranspose(slot, lane, delta) {
  stopPlayback(true);
  const resp = await invoke("edit_transpose_tile_cmd", { slotIdx: slot, lane, delta });
  applyState(resp.state, true);
  if (resp.audition_tiles?.length) auditionTiles(resp.audition_tiles);
}

async function doEditNudge(slot, lane, deltaSlots) {
  stopPlayback(true);
  const resp = await invoke("edit_nudge_tile_cmd", { slotIdx: slot, lane, deltaSlots });
  if (resp.moved_slot != null) {
    applyState(resp.state, true);
    app.selectedSlot = resp.moved_slot;
    app.selectedLane = lane;
    autoScrollToPosTiles(app.selectedSlot * resp.state.result.grid_unit, true);
    updateSelectionHint();
    renderAllCanvases();
  } else {
    showToast("目标位置存在地砖碰撞，无法微移");
  }
}

async function doEditInsertSpace(slot) {
  stopPlayback(true);
  const resp = await invoke("edit_insert_space_cmd", { slotIdx: slot });
  applyState(resp.state, true);
  if (resp.moved_slot != null) app.selectedSlot = resp.moved_slot;
  updateSelectionHint();
  renderAllCanvases();
}

async function doEditDeleteSpace(slot) {
  stopPlayback(true);
  const resp = await invoke("edit_delete_space_cmd", { slotIdx: slot });
  if (resp.moved_slot != null) {
    applyState(resp.state, true);
    app.selectedSlot = resp.moved_slot;
    updateSelectionHint();
    renderAllCanvases();
  } else {
    showToast("此处已有地砖或删空会导致重叠");
  }
}

async function doUndo() {
  if (!app.state?.can_undo) return;
  stopPlayback(true);
  const next = await invoke("undo_edit_cmd");
  applyState(next, true);
  showToast("已撤销");
}

async function doRedo() {
  if (!app.state?.can_redo) return;
  stopPlayback(true);
  const next = await invoke("redo_edit_cmd");
  applyState(next, true);
  showToast("已重做");
}

function seekOrPlayTilesAtPos(posTiles) {
  const res = app.state?.result;
  if (!res || res.effective_tiles_per_sec <= 0) return;
  const targetSec = Math.max(0, posTiles / res.effective_tiles_per_sec);
  if (app.playMode === "tiles" && app.playState !== "stopped") {
    seekPlayback(targetSec);
  } else {
    playTiles(targetSec);
  }
}

// ======================================================================
// High-Resolution PNG Blueprint Export (Rendered on Offscreen Canvas -> Saved via Rust rfd)
// ======================================================================
async function exportPngBlueprint() {
  const song = app.state?.song;
  const res = app.state?.result;
  if (!song || !res || !res.steps.length) return;

  const tilesPerRow = 28;
  const totalTiles = Math.max(1, res.stats.total_length_tiles);
  const rows = Math.max(1, Math.ceil(totalTiles / tilesPerRow));
  const dual = res.layout_mode === "dual";
  const halfMode = res.grid_unit < 0.75;

  const cellSize = 42, cellGap = 5, seamGap = 9;
  const stride = cellSize + cellGap;
  const marginX = dual ? 58 : 34;
  const headerH = 122;
  const rowH = dual ? (cellSize * 2 + seamGap + 60) : (cellSize + 56);
  const footerH = 34;

  const rowSpan = Math.min(Math.ceil(totalTiles), tilesPerRow);
  const imgW = Math.max(980, marginX + 34 + rowSpan * stride + 50);
  const imgH = headerH + rows * rowH + footerH;

  const scale = 2; // Retina crisp 2x export
  const cvs = document.createElement("canvas");
  cvs.width = imgW * scale;
  cvs.height = imgH * scale;
  const ctx = cvs.getContext("2d");
  ctx.scale(scale, scale);

  ctx.fillStyle = "#f8fafc";
  ctx.fillRect(0, 0, imgW, imgH);

  // Header
  ctx.fillStyle = "#ffffff";
  ctx.strokeStyle = "#cbd5e1";
  ctx.lineWidth = 1;
  drawRoundRect(ctx, 20, 14, imgW - 40, headerH - 24, 12);
  ctx.fill();
  ctx.stroke();

  const modeTag = dual ? "双列并排踩双音" : "单直线音轨";
  const precTag = halfMode ? "0.5格半格精度" : "整格精度";
  ctx.fillStyle = "#1e293b";
  ctx.font = "bold 17px 'Microsoft YaHei UI', sans-serif";
  ctx.textBaseline = "middle";
  ctx.fillText(`《星布谷地》音乐地砖铺设蓝图（${modeTag} · ${precTag}）· ${song.name}`, 36, 36);

  const speedStr = res.speed_mode === "run" ? "跑步(2.70s/20格)" : "走路(3.85s/20格)";
  ctx.fillStyle = "#475569";
  ctx.font = "12px 'Microsoft YaHei UI', sans-serif";
  ctx.fillText(
    `速度：${speedStr}  |  每拍 ${fmtGrid(res.effective_tiles_per_beat)} 格  |  曲速：${res.original_bpm.toFixed(1)} → ${res.effective_bpm.toFixed(1)} BPM (${res.tempo_ratio.toFixed(2)}x)  |  总长：${fmtGrid(res.stats.total_length_tiles)} 格  |  地砖：${res.stats.placed_tiles} 块  |  移调：${res.effective_transpose >= 0 ? "+" : ""}${res.effective_transpose}`,
    36,
    60
  );

  let px = 36;
  ctx.textAlign = "center";
  app.state.tile_specs.forEach((spec, i) => {
    const [pLbl] = tileLabels(i);
    ctx.fillStyle = spec.color_hex;
    drawRoundRect(ctx, px, 78, 102, 22, 6);
    ctx.fill();
    ctx.fillStyle = spec.text_hex;
    ctx.font = "bold 11px 'Microsoft YaHei UI', sans-serif";
    ctx.fillText(`${pLbl}(${spec.jianpu}) ×${res.stats.tile_counts[i] || 0}`, px + 51, 89);
    px += 110;
  });

  const activeSteps = res.steps.filter((s) => s.primary || s.secondary);
  const drawPngTile = (x, y, placed) => {
    const spec = app.state.tile_specs[placed.tile_index];
    ctx.fillStyle = spec.color_hex;
    ctx.strokeStyle = spec.border_hex;
    ctx.lineWidth = 1.5;
    drawRoundRect(ctx, x, y, cellSize, cellSize, 7);
    ctx.fill();
    ctx.stroke();
    const [pLbl, sLbl] = tileLabels(placed.tile_index);
    ctx.fillStyle = spec.text_hex;
    ctx.font = "bold 13px 'Microsoft YaHei UI', sans-serif";
    ctx.fillText(pLbl, x + cellSize / 2, y + 15);
    ctx.font = "10px 'Microsoft YaHei UI', sans-serif";
    ctx.fillText(sLbl, x + cellSize / 2, y + 32);
  };

  for (let r = 0; r < rows; r++) {
    const rowStart = r * tilesPerRow;
    const rowEnd = Math.min(Math.ceil(totalTiles), rowStart + tilesPerRow);
    const rowLen = Math.max(1, rowEnd - rowStart);
    const yBase = headerH + r * rowH;

    ctx.textAlign = "left";
    ctx.fillStyle = "#334155";
    ctx.font = "bold 12px 'Microsoft YaHei UI', sans-serif";
    ctx.fillText(`直线段 #${r + 1}（位置 ${rowStart} ~ ${rowEnd} 格 → 首尾顺接铺成一整条直线）`, marginX, yBase + 10);

    const stripH = dual ? (cellSize * 2 + seamGap + 14) : (cellSize + 12);
    ctx.fillStyle = "#eef2f7";
    ctx.strokeStyle = "#dce3ec";
    ctx.lineWidth = 1;
    drawRoundRect(ctx, marginX - 6, yBase + 24, rowLen * stride + 14, stripH, 10);
    ctx.fill();
    ctx.stroke();

    const y1 = yBase + 30;
    const y2 = y1 + cellSize + seamGap;
    ctx.textAlign = "center";
    if (dual) {
      ctx.font = "bold 11px 'Microsoft YaHei UI', sans-serif";
      ctx.fillStyle = "#334155";
      ctx.fillText("主排", marginX / 2 - 4, y1 + cellSize / 2);
      ctx.fillStyle = "#64748b";
      ctx.fillText("副排", marginX / 2 - 4, y2 + cellSize / 2);
      ctx.save();
      ctx.strokeStyle = "#f59e0b";
      ctx.lineWidth = 1.5;
      ctx.setLineDash([5, 4]);
      ctx.beginPath();
      ctx.moveTo(marginX - 2, y1 + cellSize + seamGap * 0.5);
      ctx.lineTo(marginX + rowLen * stride + 4, y1 + cellSize + seamGap * 0.5);
      ctx.stroke();
      ctx.restore();
    }

    for (let lk = 0; lk < rowLen; lk++) {
      const gx = marginX + lk * stride;
      drawEmptyBox(ctx, gx, y1, cellSize, halfMode, false, false);
      if (dual) drawEmptyBox(ctx, gx, y2, cellSize, halfMode, true, false);
      const absK = rowStart + lk;
      if (absK % 5 === 0 || lk === 0 || lk === rowLen - 1) {
        ctx.fillStyle = "#64748b";
        ctx.font = "10px Consolas, monospace";
        ctx.fillText(String(absK), gx + 4, (dual ? y2 : y1) + cellSize + 12);
      }
    }

    for (const step of activeSteps) {
      const pos = step.cell_index * res.grid_unit;
      if (pos < rowStart || pos >= rowEnd) continue;
      const tx = marginX + (pos - rowStart) * stride;
      const isDyad = !!(step.primary && step.secondary);
      const isBk = isDyad && step.primary.is_black_key_sim && step.secondary.is_black_key_sim;
      if (dual && isDyad) {
        ctx.fillStyle = isBk ? "#f59e0b" : "#6366f1";
        drawRoundRect(ctx, tx + cellSize / 2 - 5, y1 + cellSize - 2, 10, seamGap + 4, 3);
        ctx.fill();
      }
      if (step.primary) drawPngTile(tx, y1, step.primary);
      if (dual && step.secondary) drawPngTile(tx, y2, step.secondary);
      if (dual && isDyad) {
        const sy = y1 + cellSize + seamGap * 0.5;
        ctx.fillStyle = isBk ? "#d97706" : "#4f46e5";
        drawRoundRect(ctx, tx + cellSize / 2 - 9, sy - 6, 18, 12, 5);
        ctx.fill();
        ctx.fillStyle = "#ffffff";
        ctx.font = "bold 9px 'Microsoft YaHei UI', sans-serif";
        ctx.fillText(isBk ? "♯" : "双", tx + cellSize / 2, sy);
      }
    }
  }

  ctx.textAlign = "right";
  ctx.fillStyle = "#94a3b8";
  ctx.font = "11px 'Microsoft YaHei UI', sans-serif";
  ctx.fillText("每个虚线框为 1 格，中间点线为 0.5 半格线；各行首尾顺接铺成一整条直线。", imgW - 24, imgH - 15);

  const dataUrl = cvs.toDataURL("image/png");
  const pngBase64 = dataUrl.replace(/^data:image\/png;base64,/, "");
  const defaultName = `${song.name}_星布谷地_${dual ? "双列双音" : "单直线"}.png`;
  try {
    const saved = await invoke("save_png_blueprint", { pngBase64, defaultName });
    if (saved) showToast(`蓝图 PNG 已保存`);
  } catch (e) {
    showToast(`导出失败: ${e}`);
  }
}

// ======================================================================
// Event Wiring & Global Shortcuts
// ======================================================================
function wireEvents() {
  // Top buttons
  $("btnOpen").addEventListener("click", async () => {
    try {
      stopPlayback(true);
      const next = await invoke("open_midi_dialog");
      if (next) { applyState(next, false); showToast(`已加载 ${next.song.name}`); }
    } catch (e) { showToast(`打开失败: ${e}`); }
  });

  const toggleFloatingMenu = (menuEl, anchorBtn, alignRight = false) => {
    const isHidden = menuEl.classList.contains("hidden");
    $("sampleMenu").classList.add("hidden");
    $("exportMenu").classList.add("hidden");
    if (!isHidden) return;
    const rect = anchorBtn.getBoundingClientRect();
    menuEl.classList.remove("hidden");
    const mw = menuEl.offsetWidth || 224;
    const left = alignRight
      ? Math.max(8, rect.right - mw)
      : Math.min(window.innerWidth - mw - 8, rect.left);
    menuEl.style.left = `${left}px`;
    menuEl.style.top = `${rect.bottom + 6}px`;
  };

  $("btnSamples").addEventListener("click", (e) => {
    e.stopPropagation();
    toggleFloatingMenu($("sampleMenu"), $("btnSamples"), false);
  });
  $("btnExportMenu").addEventListener("click", (e) => {
    e.stopPropagation();
    toggleFloatingMenu($("exportMenu"), $("btnExportMenu"), true);
  });
  $("sampleMenu").querySelectorAll("button").forEach((btn) => {
    btn.addEventListener("click", async () => {
      $("sampleMenu").classList.add("hidden");
      stopPlayback(true);
      const next = await invoke("load_sample_song", { sampleId: btn.dataset.sample });
      applyState(next, false);
      showToast(`已加载 ${next.song.name}`);
    });
  });

  document.addEventListener("click", () => {
    $("sampleMenu").classList.add("hidden");
    $("exportMenu").classList.add("hidden");
    hideContextMenu();
  });

  $("btnCopyText").addEventListener("click", async () => {
    $("exportMenu").classList.add("hidden");
    try {
      const txt = await invoke("get_text_blueprint", { labelMode: app.labelMode });
      await navigator.clipboard.writeText(txt);
      showToast("已复制铺设文本表");
    } catch (e) { showToast(`复制失败: ${e}`); }
  });

  $("btnExportPng").addEventListener("click", () => {
    $("exportMenu").classList.add("hidden");
    exportPngBlueprint();
  });
  $("btnExportMidi").addEventListener("click", async () => {
    $("exportMenu").classList.add("hidden");
    try {
      const saved = await invoke("export_midi_dialog");
      if (saved) showToast("标准 MIDI (.mid) 已导出");
    } catch (e) { showToast(`导出 MIDI 失败: ${e}`); }
  });
  $("btnAudioStudio").addEventListener("click", () => openAudioStudioModal());
  $("btnCloseAudioModal").addEventListener("click", () => closeAudioStudioModal());
  $("audioModal").addEventListener("click", (e) => {
    if (e.target === $("audioModal") && !app.audioBusy) closeAudioStudioModal();
  });
  wireAudioStudioEvents();
  $("btnShortcuts").addEventListener("click", () => $("shortcutsModal").classList.remove("hidden"));
  $("btnCloseModal").addEventListener("click", () => $("shortcutsModal").classList.add("hidden"));
  $("shortcutsModal").addEventListener("click", (e) => {
    if (e.target === $("shortcutsModal")) $("shortcutsModal").classList.add("hidden");
  });

  $("btnTheme").addEventListener("click", () => {
    const cur = document.documentElement.getAttribute("data-theme");
    setTheme(cur === "dark" ? "light" : "dark");
  });
  $("btnSettings").addEventListener("click", () => openSettingsModal());
  $("btnCloseSettingsModal").addEventListener("click", () => $("settingsModal").classList.add("hidden"));
  $("settingsModal").addEventListener("click", (e) => {
    if (e.target === $("settingsModal")) $("settingsModal").classList.add("hidden");
  });
  $("btnSetThemeLight").addEventListener("click", () => setTheme("light"));
  $("btnSetThemeDark").addEventListener("click", () => setTheme("dark"));
  $("selSettingsLabelMode").addEventListener("change", () => {
    $("selLabelMode").value = $("selSettingsLabelMode").value;
    $("selLabelMode").dispatchEvent(new Event("change"));
  });
  $("chkSettingsExpandTrim").addEventListener("change", () => {
    app.trimExpanded = $("chkSettingsExpandTrim").checked;
    updateTrimZoomButtons();
    requestAnimationFrame(() => renderAllCanvases());
    setTimeout(() => renderAllCanvases(), 180);
  });
  $("btnOpenModelsDir").addEventListener("click", async () => {
    try { await invoke("open_app_folder", { target: "models" }); } catch (e) { showToast(`打开目录失败: ${e}`); }
  });
  $("btnOpenAppDir").addEventListener("click", async () => {
    try { await invoke("open_app_folder", { target: "app" }); } catch (e) { showToast(`打开目录失败: ${e}`); }
  });
  $("btnCheckUpdate").addEventListener("click", () => runCheckGithubUpdate());
  $("btnOpenReleasePage").addEventListener("click", async () => {
    const url = app.latestReleaseUrl || app.appInfo?.releases_url || "https://github.com/Ryuz1nc/PetitPlanet-Midi/releases";
    try { await invoke("open_external_url", { url }); } catch (e) { showToast(`打开页面失败: ${e}`); }
  });
  $("btnOpenRepo").addEventListener("click", async () => {
    const url = app.appInfo?.repo_url || "https://github.com/Ryuz1nc/PetitPlanet-Midi";
    try { await invoke("open_external_url", { url }); } catch (e) { showToast(`打开项目主页失败: ${e}`); }
  });
  $("btnOpenReleases").addEventListener("click", async () => {
    const url = app.appInfo?.releases_url || "https://github.com/Ryuz1nc/PetitPlanet-Midi/releases";
    try { await invoke("open_external_url", { url }); } catch (e) { showToast(`打开 Releases 失败: ${e}`); }
  });
  $("btnOpenIssues").addEventListener("click", async () => {
    const url = app.appInfo?.issues_url || "https://github.com/Ryuz1nc/PetitPlanet-Midi/issues";
    try { await invoke("open_external_url", { url }); } catch (e) { showToast(`打开 Issues 失败: ${e}`); }
  });
  $("btnSettingsShortcuts").addEventListener("click", () => {
    $("settingsModal").classList.add("hidden");
    $("shortcutsModal").classList.remove("hidden");
  });

  // Track & conversion controls
  $("selTrack").addEventListener("change", () => syncConfig());
  $("chkTrimSilence").addEventListener("change", () => syncConfig());
  $("btnResetClip").addEventListener("click", () => {
    if (!app.state?.song) return;
    app.trimZoomed = false;
    updateTrimZoomButtons();
    syncConfig({ clip_start_sec: 0, clip_end_sec: app.state.song.duration_sec, pitch_min: null, pitch_max: null });
  });
  $("btnAutoOctaveBand").addEventListener("click", async () => {
    if (!app.state?.song) return;
    stopPlayback(true);
    try {
      const next = await invoke("auto_one_octave_band");
      applyState(next, false);
      if (next.config.pitch_min != null && next.config.pitch_max != null) {
        showToast(`已锁定 1 八度音域：${midiName(next.config.pitch_min)} ~ ${midiName(next.config.pitch_max)}（按住绿框内可直接上下平移）`);
      }
    } catch (e) { showToast(`框选失败: ${e}`); }
  });
  $("btnResetPitchBand").addEventListener("click", () => {
    if (!app.state?.song) return;
    syncConfig({ pitch_min: null, pitch_max: null });
  });
  const nudgePitchBand = (delta) => {
    const cfg = app.state?.config;
    if (!cfg || (cfg.pitch_min == null && cfg.pitch_max == null)) return;
    const { minP, maxP } = getTrimmerPitchBounds();
    const lo = cfg.pitch_min ?? minP;
    const hi = cfg.pitch_max ?? maxP;
    const span = hi - lo;
    const newLo = Math.max(0, Math.min(127 - span, lo + delta));
    syncConfig({ pitch_min: newLo, pitch_max: newLo + span });
  };
  $("btnPitchUp").addEventListener("click", (e) => nudgePitchBand(e.shiftKey ? 3 : 1));
  $("btnPitchDown").addEventListener("click", (e) => nudgePitchBand(e.shiftKey ? -3 : -1));

  $("btnTrimZoom").addEventListener("click", () => {
    if (!app.state?.song) return;
    if (app.trimZoomed) {
      app.trimZoomed = false;
    } else {
      app.trimZoomed = true;
      focusTrimmerOnClip();
    }
    updateTrimZoomButtons();
    renderTrimmer();
  });
  $("btnTrimExpand").addEventListener("click", () => {
    app.trimExpanded = !app.trimExpanded;
    updateTrimZoomButtons();
    // Re-render after CSS height transition settles
    requestAnimationFrame(() => renderAllCanvases());
    setTimeout(() => renderAllCanvases(), 180);
  });

  const onClipSecInput = () => {
    if (!app.state?.song) return;
    const s = Math.max(0, Number($("inpStartSec").value) || 0);
    const e = Math.min(app.state.song.duration_sec, Math.max(s + 0.1, Number($("inpEndSec").value) || app.state.song.duration_sec));
    syncConfig({ clip_start_sec: s, clip_end_sec: e });
  };
  $("inpStartSec").addEventListener("change", onClipSecInput);
  $("inpEndSec").addEventListener("change", onClipSecInput);

  const onClipBarInput = () => {
    if (!app.state?.song) return;
    const b1 = Math.max(1, Number($("inpStartBar").value) || 1);
    const b2 = Math.max(b1 + 0.25, Number($("inpEndBar").value) || app.state.song.total_bars);
    syncConfig({ clip_start_sec: barToSec(b1), clip_end_sec: barToSec(b2) });
  };
  $("inpStartBar").addEventListener("change", onClipBarInput);
  $("inpEndBar").addEventListener("change", onClipBarInput);

  $("btnWalk").addEventListener("click", () => syncConfig({ speed_mode: "walk" }));
  $("btnRun").addEventListener("click", () => syncConfig({ speed_mode: "run" }));
  $("chkHalfGrid").addEventListener("change", () => {
    const allow = $("chkHalfGrid").checked;
    populateTpbSelect(allow, Number($("selTpb").value) || 2.5);
    syncConfig({ allow_half_grid: allow });
  });
  $("chkAutoTpb").addEventListener("change", () => syncConfig());
  $("selTpb").addEventListener("change", () => syncConfig());

  $("chkAutoTranspose").addEventListener("change", () => syncConfig());
  $("inpTranspose").addEventListener("change", () => syncConfig());
  $("selChordPolicy").addEventListener("change", () => syncConfig());
  $("inpMinVel").addEventListener("change", () => syncConfig());
  $("btnAutoVel").addEventListener("click", async () => {
    stopPlayback(true);
    const next = await invoke("auto_detect_velocity");
    applyState(next, false);
    showToast(`已自动设定最低响度：${next.config.min_melody_velocity}`);
  });
  $("chkFilterAccomp").addEventListener("change", () => syncConfig());
  $("chkFilterLeap").addEventListener("change", () => syncConfig());
  $("selOctave").addEventListener("change", () => syncConfig());
  $("selAccidental").addEventListener("change", () => syncConfig());
  $("selCollision").addEventListener("change", () => syncConfig());

  $("btnSingle").addEventListener("click", () => syncConfig({ layout_mode: "single" }));
  $("btnDual").addEventListener("click", () => syncConfig({ layout_mode: "dual" }));
  $("chkDualBlackSim").addEventListener("change", () => syncConfig());
  $("selDualHarmony").addEventListener("change", () => syncConfig());

  $("btnUndo").addEventListener("click", doUndo);
  $("btnRedo").addEventListener("click", doRedo);
  $("btnResetEdits").addEventListener("click", async () => {
    stopPlayback(true);
    const next = await invoke("reset_edits_cmd");
    applyState(next, false);
    showToast("已重置全部手动微调");
  });

  $("selLabelMode").addEventListener("change", () => {
    app.labelMode = $("selLabelMode").value;
    $("selSettingsLabelMode").value = app.labelMode;
    if (app.state?.result) {
      renderTilePads(app.state.tile_specs, app.state.result.stats.tile_counts);
    }
    renderRunway();
  });
  $("rngZoom").addEventListener("input", () => {
    app.cellSize = Number($("rngZoom").value);
    renderAllCanvases();
  });

  // Transport buttons
  $("btnPlayOrig").addEventListener("click", () => playOriginal(0));
  $("btnPlayTiles").addEventListener("click", () => playTiles(0));
  $("btnPlayVocals").addEventListener("click", () => playVocalsForSong(0));
  $("btnPause").addEventListener("click", () => {
    if (app.playState === "playing") pausePlayback();
    else if (app.playState === "paused") resumePlayback();
  });
  $("btnStop").addEventListener("click", () => stopPlayback(true));
  $("rngVolume").addEventListener("input", () => {
    if (app.gainNode) app.gainNode.gain.value = volumeToGain($("rngVolume").value);
  });
  $("rngProgress").addEventListener("pointerdown", () => { app.scrubbingProgress = true; });
  $("rngProgress").addEventListener("pointerup", () => {
    app.scrubbingProgress = false;
    if (app.playDuration > 0 && app.playMode !== "none") {
      seekPlayback((Number($("rngProgress").value) / 1000) * app.playDuration);
    }
  });

  // 2D Trimmer mouse interactions (Time X + Pitch Band Y with non-overlapping exterior handles!)
  const trimCvs = $("trimmerCanvas");
  const getTrimBoxMetrics = (rect) => {
    const dur = app.state.song.duration_sec;
    const cfg = app.state.config;
    const bounds = getTrimmerPitchBounds();
    const hasBand = cfg.pitch_min != null || cfg.pitch_max != null;
    const pLo = cfg.pitch_min ?? bounds.minP;
    const pHi = cfg.pitch_max ?? bounds.maxP;
    const trackH = Math.max(10, rect.height - TRIM_TOP - TRIM_BOT);
    const span = Math.max(1, bounds.maxP - bounds.minP);
    const nh = Math.max(2.8, Math.min(7.5, (trackH - 12) / Math.max(12, span * 0.92)));
    const lx = Math.max(TRIM_L, Math.min(rect.width - TRIM_R, trimSecToX(cfg.clip_start_sec, rect.width)));
    const rx = Math.max(TRIM_L, Math.min(rect.width - TRIM_R, trimSecToX(cfg.clip_end_sec ?? dur, rect.width)));
    const ty = hasBand ? Math.max(TRIM_TOP, trimPitchToY(pHi, rect.height, bounds) - nh * 0.55) : TRIM_TOP;
    const by = hasBand ? Math.min(TRIM_TOP + trackH, trimPitchToY(pLo, rect.height, bounds) + nh * 0.55) : (TRIM_TOP + trackH);
    return { dur, bounds, hasBand, pLo, pHi, lx, rx, ty, by };
  };

  // Hit-testing with exterior resize handles so even a 10px-tall 1-octave box ALWAYS keeps a draggable interior!
  const hitTestTrimBox = (x, y, m) => {
    const boxW = Math.max(4, m.rx - m.lx);
    const boxH = Math.max(8, m.by - m.ty);
    const insidePadX = Math.min(5, boxW * 0.18);
    const insidePadY = Math.min(3, boxH * 0.18);
    const inXSpan = x >= m.lx - 10 && x <= m.rx + 10;
    const inYSpan = y >= m.ty - 10 && y <= m.by + 10;

    // 1. Exterior Top & Bottom handles (sit above ty and below by!)
    if (inXSpan && y >= m.ty - 10 && y <= m.ty + insidePadY) return "top";
    if (inXSpan && y >= m.by - insidePadY && y <= m.by + 10) return "bottom";
    // 2. Exterior Left & Right handles
    if (inYSpan && x >= m.lx - 10 && x <= m.lx + insidePadX) return "left";
    if (inYSpan && x >= m.rx - insidePadX && x <= m.rx + 10) return "right";
    // 3. Anywhere inside the box = smooth drag (never swallowed by top/bottom handles!)
    if (x > m.lx + insidePadX && x < m.rx - insidePadX && y > m.ty + insidePadY && y < m.by - insidePadY) {
      return "move";
    }
    return "outside";
  };

  // Mouse wheel on piano roll: Ctrl+wheel zooms time, plain wheel scrolls time when zoomed!
  trimCvs.addEventListener("wheel", (e) => {
    if (!app.state?.song) return;
    const dur = Math.max(0.5, app.state.song.duration_sec);
    if (e.ctrlKey) {
      e.preventDefault();
      const rect = trimCvs.getBoundingClientRect();
      const focusSec = trimXToSec(e.clientX - rect.left, rect.width);
      const { vStart, vEnd } = getTrimmerViewRange();
      const curSpan = vEnd - vStart;
      const factor = e.deltaY < 0 ? 0.72 : 1.38;
      const newSpan = Math.max(3.0, Math.min(dur, curSpan * factor));
      if (newSpan >= dur * 0.98) {
        app.trimZoomed = false;
        app.trimViewStart = 0;
        app.trimViewEnd = dur;
      } else {
        const rel = (focusSec - vStart) / Math.max(0.001, curSpan);
        let ns = focusSec - rel * newSpan;
        ns = Math.max(0, Math.min(dur - newSpan, ns));
        app.trimZoomed = true;
        app.trimViewStart = ns;
        app.trimViewEnd = ns + newSpan;
      }
      updateTrimZoomButtons();
      renderTrimmer();
    } else if (app.trimZoomed) {
      e.preventDefault();
      const { vStart, vEnd } = getTrimmerViewRange();
      const span = vEnd - vStart;
      const shift = (e.deltaY > 0 ? 1 : -1) * span * 0.14;
      const ns = Math.max(0, Math.min(dur - span, vStart + shift));
      app.trimViewStart = ns;
      app.trimViewEnd = ns + span;
      renderTrimmer();
    }
  }, { passive: false });

  trimCvs.addEventListener("pointerdown", (e) => {
    if (!app.state?.song) return;
    const rect = trimCvs.getBoundingClientRect();
    const x = e.clientX - rect.left;
    const y = e.clientY - rect.top;
    const m = getTrimBoxMetrics(rect);

    if (y < TRIM_TOP - 8) {
      if (app.playState !== "stopped" && app.state.result) {
        const sec = trimXToSec(x, rect.width);
        const ratio = app.playMode === "tiles" ? app.state.result.tempo_ratio : ($("chkSyncOrigSpeed").checked ? app.state.result.tempo_ratio : 1);
        seekPlayback(Math.max(0, (sec - app.state.result.clip_origin_sec) / Math.max(0.25, ratio)));
      }
      return;
    }

    const sec = trimXToSec(x, rect.width);
    const pitch = trimYToPitch(y, rect.height, m.bounds);
    let mode = hitTestTrimBox(x, y, m);

    if (mode === "outside") {
      if (x < m.lx) {
        mode = "left";
        app.state.config.clip_start_sec = sec;
      } else if (x > m.rx) {
        mode = "right";
        app.state.config.clip_end_sec = sec;
      } else if (y < m.ty) {
        mode = "top";
        app.state.config.pitch_max = Math.max(m.pLo + 2, pitch);
        app.state.config.pitch_min = m.pLo;
      } else {
        mode = "bottom";
        app.state.config.pitch_min = Math.min(m.pHi - 2, pitch);
        app.state.config.pitch_max = m.pHi;
      }
    }

    app.trimDrag = {
      mode,
      anchorX: x,
      anchorY: y,
      anchorSec: sec,
      anchorPitch: pitch,
      axisLock: null, // null | "x" | "y" | "xy" (smart axis lock when sliding a 1-octave box!)
      origS: app.state.config.clip_start_sec,
      origE: app.state.config.clip_end_sec ?? m.dur,
      origPLo: m.pLo,
      origPHi: m.pHi,
      hadBand: m.hasBand,
    };
    trimCvs.setPointerCapture(e.pointerId);
    updatePitchBandUI();
    renderTrimmer();
  });

  trimCvs.addEventListener("pointermove", (e) => {
    if (!app.state?.song) return;
    const rect = trimCvs.getBoundingClientRect();
    const x = e.clientX - rect.left;
    const y = e.clientY - rect.top;
    const m = getTrimBoxMetrics(rect);

    if (!app.trimDrag) {
      const hit = hitTestTrimBox(x, y, m);
      trimCvs.style.cursor =
        (hit === "left" || hit === "right") ? "ew-resize"
        : (hit === "top" || hit === "bottom") ? "ns-resize"
        : (hit === "move") ? "grab"
        : "pointer";
      return;
    }

    const sec = trimXToSec(x, rect.width);
    const pitch = trimYToPitch(y, rect.height, m.bounds);
    const minSpanSec = Math.min(0.3, m.dur);
    const cfg = app.state.config;

    if (app.trimDrag.mode === "left") {
      cfg.clip_start_sec = Math.max(0, Math.min(sec, (cfg.clip_end_sec ?? m.dur) - minSpanSec));
    } else if (app.trimDrag.mode === "right") {
      cfg.clip_end_sec = Math.min(m.dur, Math.max(sec, cfg.clip_start_sec + minSpanSec));
    } else if (app.trimDrag.mode === "top") {
      const lo = app.trimDrag.origPLo;
      const newHi = Math.max(lo + 2, Math.min(m.bounds.maxP, pitch));
      cfg.pitch_min = lo;
      cfg.pitch_max = newHi;
      if (cfg.pitch_min <= m.bounds.minP && cfg.pitch_max >= m.bounds.maxP) {
        cfg.pitch_min = null; cfg.pitch_max = null;
      }
    } else if (app.trimDrag.mode === "bottom") {
      const hi = app.trimDrag.origPHi;
      const newLo = Math.min(hi - 2, Math.max(m.bounds.minP, pitch));
      cfg.pitch_min = newLo;
      cfg.pitch_max = hi;
      if (cfg.pitch_min <= m.bounds.minP && cfg.pitch_max >= m.bounds.maxP) {
        cfg.pitch_min = null; cfg.pitch_max = null;
      }
    } else if (app.trimDrag.mode === "move") {
      // Smart axis lock: drag straight up/down to sweep pitch band cleanly without bumping time!
      // Drag left/right to pan time without bumping pitch! Hold Shift for free 2D drag.
      if (e.shiftKey) {
        app.trimDrag.axisLock = "xy";
      } else if (!app.trimDrag.axisLock) {
        const adx = Math.abs(x - app.trimDrag.anchorX);
        const ady = Math.abs(y - app.trimDrag.anchorY);
        if (adx > 5 || ady > 5) {
          if (app.trimDrag.hadBand && ady >= adx * 1.15) app.trimDrag.axisLock = "y";
          else if (adx >= ady * 1.15) app.trimDrag.axisLock = "x";
          else app.trimDrag.axisLock = app.trimDrag.hadBand ? "xy" : "x";
        }
      }
      const lock = app.trimDrag.axisLock || (app.trimDrag.hadBand ? "y" : "x");
      if (lock === "x" || lock === "xy") {
        const spanSec = app.trimDrag.origE - app.trimDrag.origS;
        const ns = Math.max(0, Math.min(m.dur - spanSec, app.trimDrag.origS + (sec - app.trimDrag.anchorSec)));
        cfg.clip_start_sec = ns;
        cfg.clip_end_sec = ns + spanSec;
      }
      if (app.trimDrag.hadBand && (lock === "y" || lock === "xy")) {
        const pSpan = app.trimDrag.origPHi - app.trimDrag.origPLo;
        const dp = pitch - app.trimDrag.anchorPitch;
        const nLo = Math.max(m.bounds.minP, Math.min(m.bounds.maxP - pSpan, app.trimDrag.origPLo + dp));
        cfg.pitch_min = nLo;
        cfg.pitch_max = nLo + pSpan;
      }
    }

    $("inpStartSec").value = cfg.clip_start_sec.toFixed(2);
    $("inpEndSec").value = (cfg.clip_end_sec ?? m.dur).toFixed(2);
    $("inpStartBar").value = secToBar(cfg.clip_start_sec).toFixed(1);
    $("inpEndBar").value = secToBar(cfg.clip_end_sec ?? m.dur).toFixed(1);
    updatePitchBandUI();
    renderTrimmer();
  });

  trimCvs.addEventListener("pointerup", () => {
    if (!app.trimDrag) return;
    app.trimDrag = null;
    syncConfig({
      clip_start_sec: app.state.config.clip_start_sec,
      clip_end_sec: app.state.config.clip_end_sec,
      pitch_min: app.state.config.pitch_min,
      pitch_max: app.state.config.pitch_max,
    });
  });

  // Runway canvas mouse interactions
  const runCvs = $("runwayCanvas");
  runCvs.addEventListener("wheel", (e) => {
    e.preventDefault();
    const delta = Math.abs(e.deltaY) >= Math.abs(e.deltaX) ? e.deltaY : e.deltaX;
    if (e.ctrlKey) {
      app.cellSize = Math.max(30, Math.min(66, app.cellSize + (delta < 0 ? 4 : -4)));
      $("rngZoom").value = String(app.cellSize);
    } else {
      app.scrollX += delta * 1.1;
    }
    renderAllCanvases();
  }, { passive: false });

  runCvs.addEventListener("pointermove", (e) => {
    const rect = runCvs.getBoundingClientRect();
    const hit = hitTestRunway(e.clientX - rect.left, e.clientY - rect.top);
    if (hit.slot !== app.hoverSlot) {
      app.hoverSlot = hit.slot;
      renderRunway();
    }
    const tip = $("canvasTooltip");
    if (hit.slot >= 0 && !hit.inRuler && app.state?.result) {
      runCvs.style.cursor = hit.tile ? "pointer" : "default";
      const res = app.state.result;
      if (hit.tile) {
        const spec = app.state.tile_specs[hit.tile.tile_index];
        const step = res.steps[hit.slot];
        if (step?.primary && step?.secondary) {
          const sp1 = app.state.tile_specs[step.primary.tile_index];
          const sp2 = app.state.tile_specs[step.secondary.tile_index];
          const kind = (step.primary.is_black_key_sim && step.secondary.is_black_key_sim) ? "双砖黑键模拟" : "双音和声";
          tip.textContent =
            `位置 ${fmtGrid(hit.tile.pos_tiles)} 格 · ${kind}\n` +
            `主排：${sp1.solfege}(${sp1.jianpu}) + 副排：${sp2.solfege}(${sp2.jianpu})\n` +
            `踩踏时刻：${hit.tile.sim_time_sec.toFixed(2)}s | 点击试听 · 右键或 1~8 修改`;
        } else {
          tip.textContent =
            `位置 ${fmtGrid(hit.tile.pos_tiles)} 格 · ${spec.solfege} (${spec.jianpu} / ${spec.note_name})\n` +
            `原 MIDI：${midiName(hit.tile.source_pitch)} → 移调：${midiName(hit.tile.transposed_pitch)}\n` +
            `时刻：${hit.tile.sim_time_sec.toFixed(2)}s | 1~8 改音 · Del 删 · Alt+←/→ 微移`;
        }
      } else {
        const pos = hit.slot * res.grid_unit;
        const sec = pos / Math.max(0.1, res.effective_tiles_per_sec);
        tip.textContent = `位置 ${fmtGrid(pos)} 格（空位）· ${sec.toFixed(2)}s\n点击选中后按 1~8 可直接摆砖，或右键操作`;
      }
      tip.classList.remove("hidden");
      tip.style.left = `${Math.min(window.innerWidth - 330, e.clientX + 14)}px`;
      tip.style.top = `${Math.max(10, e.clientY - 70)}px`;
    } else {
      runCvs.style.cursor = hit.inRuler ? "pointer" : "default";
      hideTooltip();
    }
  });

  runCvs.addEventListener("pointerleave", () => {
    app.hoverSlot = -1;
    hideTooltip();
    renderRunway();
  });

  runCvs.addEventListener("pointerdown", (e) => {
    if (e.button !== 0) return;
    hideContextMenu();
    if (document.activeElement) document.activeElement.blur();
    const rect = runCvs.getBoundingClientRect();
    const hit = hitTestRunway(e.clientX - rect.left, e.clientY - rect.top);
    if (hit.inRuler) {
      seekOrPlayTilesAtPos(hit.posTiles);
      return;
    }
    if (hit.slot < 0) return;
    app.selectedSlot = hit.slot;
    app.selectedLane = hit.lane;
    updateSelectionHint();
    renderRunway();

    if (hit.tile && app.state?.result?.steps[hit.slot]) {
      const step = app.state.result.steps[hit.slot];
      const ids = [];
      if (step.primary) ids.push(step.primary.tile_index);
      if (step.secondary) ids.push(step.secondary.tile_index);
      if (ids.length) auditionTiles(ids);
    }
  });

  runCvs.addEventListener("contextmenu", (e) => {
    e.preventDefault();
    hideTooltip();
    const rect = runCvs.getBoundingClientRect();
    const hit = hitTestRunway(e.clientX - rect.left, e.clientY - rect.top);
    if (hit.slot < 0) return;
    app.selectedSlot = hit.slot;
    app.selectedLane = hit.lane;
    updateSelectionHint();
    renderRunway();
    showContextMenu(e.clientX, e.clientY, hit.slot, hit.lane, hit.tile);
  });

  // Minimap scrub interactions
  const miniCvs = $("minimapCanvas");
  const minimapPosAt = (clientX) => {
    const rect = miniCvs.getBoundingClientRect();
    const ratio = Math.max(0, Math.min(1, (clientX - rect.left) / Math.max(1, rect.width)));
    const res = app.state?.result;
    if (!res) return 0;
    return Math.round((ratio * res.stats.total_length_tiles) / res.grid_unit) * res.grid_unit;
  };
  miniCvs.addEventListener("pointerdown", (e) => {
    if (!app.state?.result?.steps?.length) return;
    app.minimapDragging = true;
    miniCvs.setPointerCapture(e.pointerId);
    const pos = minimapPosAt(e.clientX);
    app.playheadPosTiles = pos;
    autoScrollToPosTiles(pos, false);
    renderAllCanvases();
  });
  miniCvs.addEventListener("pointermove", (e) => {
    if (!app.minimapDragging) return;
    const pos = minimapPosAt(e.clientX);
    app.playheadPosTiles = pos;
    autoScrollToPosTiles(pos, false);
    renderAllCanvases();
  });
  miniCvs.addEventListener("pointerup", (e) => {
    if (!app.minimapDragging) return;
    app.minimapDragging = false;
    const pos = minimapPosAt(e.clientX);
    const res = app.state?.result;
    if (res && app.playState !== "stopped") {
      let targetSec = pos / Math.max(0.1, res.effective_tiles_per_sec);
      if ((app.playMode === "original" && !$("chkSyncOrigSpeed").checked) || app.playMode === "vocals") {
        targetSec *= Math.max(0.25, res.tempo_ratio);
      }
      seekPlayback(targetSec);
    }
  });

  // Global keyboard shortcuts
  window.addEventListener("keydown", async (e) => {
    const tag = document.activeElement?.tagName;
    const typing = tag === "INPUT" && document.activeElement.type === "number";

    if (e.key === "F1") { e.preventDefault(); $("shortcutsModal").classList.toggle("hidden"); return; }
    if (e.key === "Escape") {
      if (!$("audioModal").classList.contains("hidden")) {
        if (app.previewPlaying) { stopAudioSourcePreview(); return; }
        if (!app.audioBusy) closeAudioStudioModal();
        return;
      }
      if (!$("settingsModal").classList.contains("hidden")) { $("settingsModal").classList.add("hidden"); return; }
      if (!$("shortcutsModal").classList.contains("hidden")) { $("shortcutsModal").classList.add("hidden"); return; }
      hideContextMenu();
      if (app.playState !== "stopped") { stopPlayback(true); return; }
      if (app.selectedSlot >= 0) { app.selectedSlot = -1; updateSelectionHint(); renderRunway(); return; }
    }

    if (!$("audioModal").classList.contains("hidden")) {
      if (!typing && e.code === "Space" && app.audioInfo && !app.audioBusy) {
        e.preventDefault();
        if (app.previewPlaying) stopAudioSourcePreview();
        else if (app.vocalView) $("btnPlayVocalClip").click();
        else $("btnPlayAudioClip").click();
      }
      return;
    }

    if (e.ctrlKey && e.key.toLowerCase() === "o") { e.preventDefault(); $("btnOpen").click(); return; }
    if (e.ctrlKey && e.key.toLowerCase() === "s") { e.preventDefault(); exportPngBlueprint(); return; }
    if (e.ctrlKey && e.key.toLowerCase() === "z" && !e.shiftKey) { e.preventDefault(); doUndo(); return; }
    if ((e.ctrlKey && e.key.toLowerCase() === "y") || (e.ctrlKey && e.shiftKey && e.key.toLowerCase() === "z")) {
      e.preventDefault(); doRedo(); return;
    }

    if (typing) return;

    if (e.ctrlKey && e.key.toLowerCase() === "c") { e.preventDefault(); $("btnCopyText").click(); return; }

    if (e.code === "Space") {
      e.preventDefault();
      if (e.shiftKey) {
        if (app.playState === "playing" && app.playMode === "original") pausePlayback();
        else if (app.playState === "paused" && app.playMode === "original") resumePlayback();
        else playOriginal(0);
      } else {
        if (app.playState === "playing") pausePlayback();
        else if (app.playState === "paused") resumePlayback();
        else playTiles(0);
      }
      return;
    }

    const res = app.state?.result;
    if (!res) return;

    if (e.key === "Enter") {
      e.preventDefault();
      const slot = Math.max(0, app.selectedSlot);
      seekOrPlayTilesAtPos(slot * res.grid_unit);
      return;
    }

    if (!e.ctrlKey && !e.altKey && !e.metaKey && e.key >= "1" && e.key <= "8") {
      e.preventDefault();
      const ti = Number(e.key) - 1;
      const slot = app.selectedSlot >= 0 ? app.selectedSlot : 0;
      app.selectedSlot = slot;
      doEditSetTile(slot, app.selectedLane, ti);
      return;
    }

    if (e.key === "Delete" || e.key === "Backspace") {
      if (app.selectedSlot >= 0) {
        e.preventDefault();
        doEditDeleteTile(app.selectedSlot, app.selectedLane);
      }
      return;
    }

    if (e.key === "+" || e.key === "=") {
      e.preventDefault();
      doEditInsertSpace(app.selectedSlot >= 0 ? app.selectedSlot : 0);
      return;
    }
    if (e.key === "-") {
      if (app.selectedSlot >= 0) {
        e.preventDefault();
        doEditDeleteSpace(app.selectedSlot);
      }
      return;
    }

    if (e.key === "ArrowLeft" || e.key === "ArrowRight") {
      e.preventDefault();
      const dir = e.key === "ArrowLeft" ? -1 : 1;
      if (e.altKey) {
        if (app.selectedSlot >= 0) doEditNudge(app.selectedSlot, app.selectedLane, dir);
        return;
      }
      if (e.shiftKey) {
        const active = res.steps.filter((s) => s.primary || s.secondary).map((s) => s.cell_index);
        if (!active.length) return;
        let target = active[0];
        if (app.selectedSlot >= 0) {
          if (dir > 0) target = active.find((i) => i > app.selectedSlot) ?? active[active.length - 1];
          else target = [...active].reverse().find((i) => i < app.selectedSlot) ?? active[0];
        }
        app.selectedSlot = target;
        autoScrollToPosTiles(target * res.grid_unit, true);
        updateSelectionHint();
        renderAllCanvases();
        const st = res.steps[target];
        const ids = [];
        if (st.primary) ids.push(st.primary.tile_index);
        if (st.secondary) ids.push(st.secondary.tile_index);
        if (ids.length) auditionTiles(ids);
        return;
      }
      app.selectedSlot = app.selectedSlot < 0 ? 0 : Math.max(0, Math.min(res.steps.length, app.selectedSlot + dir));
      autoScrollToPosTiles(app.selectedSlot * res.grid_unit, true);
      updateSelectionHint();
      renderAllCanvases();
      return;
    }

    if (e.key === "ArrowUp" || e.key === "ArrowDown") {
      if (app.selectedSlot < 0) return;
      e.preventDefault();
      if (res.layout_mode === "dual" && !e.altKey) {
        app.selectedLane = e.key === "ArrowUp" ? "primary" : "secondary";
        updateSelectionHint();
        renderRunway();
        return;
      }
      doEditTranspose(app.selectedSlot, app.selectedLane, e.key === "ArrowUp" ? 1 : -1);
    }
  });

  window.addEventListener("resize", () => renderAllCanvases());

  // Native Tauri drag-and-drop events from Rust
  listen("midi-file-dropped", async (event) => {
    try {
      stopPlayback(true);
      const next = await invoke("load_midi_path", { path: event.payload });
      applyState(next, false);
      showToast(`已拖入加载 ${next.song.name}`);
    } catch (e) {
      showToast(`加载失败: ${e}`);
    }
  });

  listen("audio-file-dropped", async (event) => {
    try {
      stopPlayback(true);
      await openAudioStudioModal();
      showToast("正在解码音频波形...");
      const view = await invoke("load_audio_path", { path: event.payload });
      applyLoadedAudioView(view);
      showToast(`已载入音频 ${view.name}`);
    } catch (e) {
      showToast(`解码音频失败: ${e}`);
    }
  });

  listen("transcribe-progress", (event) => {
    const { progress, message } = event.payload || {};
    const pct = Math.max(0, Math.min(100, Math.round((progress || 0) * 100)));
    $("aiProgText").textContent = message || "正在处理...";
    $("aiProgPct").textContent = `${pct}%`;
    $("aiProgFill").style.width = `${pct}%`;
  });
}

// ======================================================================
// AI Audio-to-MIDI Studio Logic & Waveform Canvas (with Vocal Separation Preview)
// ======================================================================
function vocalMatchesSelection() {
  if (!app.vocalView) return false;
  return (
    Math.abs(app.vocalView.start_sec - app.audioClipStart) < 0.08 &&
    Math.abs(app.vocalView.end_sec - app.audioClipEnd) < 0.08
  );
}

function currentAudioPreviewSec() {
  if (app.previewPlaying && app.audioCtx) {
    return Math.min(
      app.previewDuration,
      app.previewOffsetSec + (app.audioCtx.currentTime - app.previewStartCtxTime)
    );
  }
  return app.previewOffsetSec || 0;
}

function stopAudioSourcePreview() {
  if (app.previewSrc) {
    try { app.previewSrc.onended = null; app.previewSrc.stop(); } catch (_) {}
    app.previewSrc.disconnect();
    app.previewSrc = null;
  }
  if (app.previewRafId) {
    cancelAnimationFrame(app.previewRafId);
    app.previewRafId = null;
  }
  app.previewPlaying = false;
  app.previewKind = "none";
  app.previewOffsetSec = 0;
  updateAudioStudioUI();
  renderWaveCanvas();
}

function startAudioPreviewLoop() {
  if (app.previewRafId) cancelAnimationFrame(app.previewRafId);
  const tick = () => {
    if (!app.previewPlaying) return;
    const cur = currentAudioPreviewSec();
    $("audioPreviewTime").textContent = `${fmtTime(cur)} / ${fmtTime(app.previewDuration)}`;
    if (!app.scrubbingAudioPreview && app.previewDuration > 0) {
      $("rngAudioPreview").value = String(Math.round((cur / app.previewDuration) * 1000));
    }
    renderWaveCanvas();
    app.previewRafId = requestAnimationFrame(tick);
  };
  app.previewRafId = requestAnimationFrame(tick);
}

function startAudioPreviewBuffer(buffer, kind, clipStartSec, offsetSec = 0) {
  ensureAudioCtx();
  if (app.previewSrc) {
    try { app.previewSrc.onended = null; app.previewSrc.stop(); } catch (_) {}
    app.previewSrc.disconnect();
    app.previewSrc = null;
  }
  const dur = buffer.duration || app.previewDuration || 0;
  const clamped = Math.max(0, Math.min(offsetSec, Math.max(0, dur - 0.03)));
  const src = app.audioCtx.createBufferSource();
  src.buffer = buffer;
  src.connect(app.gainNode);
  src.onended = () => {
    if (app.previewSrc === src && app.previewPlaying) {
      stopAudioSourcePreview();
    }
  };
  app.previewSrc = src;
  app.previewBuffer = buffer;
  app.previewKind = kind;
  app.previewDuration = dur;
  app.previewClipStart = clipStartSec;
  app.previewOffsetSec = clamped;
  app.previewStartCtxTime = app.audioCtx.currentTime;
  app.previewPlaying = true;
  src.start(0, clamped);
  updateAudioStudioUI();
  startAudioPreviewLoop();
}

function updateAudioStudioUI() {
  const hasAudio = !!app.audioInfo;
  const hasVocal = !!app.vocalView;
  const matched = vocalMatchesSelection();
  const isVocalMode = app.audioAiMode === "vocal_melody";

  $("btnPlayAudioClip").disabled = !hasAudio || app.audioBusy;
  $("btnPlayVocalClip").disabled = !hasVocal || app.audioBusy;
  $("btnStopAudioPreview").disabled = !app.previewPlaying;
  $("btnExportVocalsWav").classList.toggle("hidden", !hasVocal);
  $("btnExportVocalsWav").disabled = !hasVocal || app.audioBusy;

  $("btnPlayAudioClip").classList.toggle("playing", app.previewPlaying && app.previewKind === "original");
  $("btnPlayVocalClip").classList.toggle("playing", app.previewPlaying && app.previewKind === "vocals");
  $("btnPlayAudioClip").textContent = (app.previewPlaying && app.previewKind === "original") ? "⏹ 原片段" : "▶ 原片段";
  $("btnPlayVocalClip").textContent = (app.previewPlaying && app.previewKind === "vocals") ? "⏹ 分离人声" : "▶ 分离人声";

  $("waveViewSwitch").classList.toggle("hidden", !hasVocal);
  $("waveViewSwitch").querySelectorAll("button").forEach((btn) => {
    btn.classList.toggle("active", btn.dataset.waveview === app.waveViewMode);
  });

  $("btnSeparateVocals").classList.toggle("hidden", !isVocalMode);
  $("btnSeparateVocals").disabled = !hasAudio || app.audioBusy;
  $("btnSeparateVocals").textContent = matched ? "🎤 重新分离" : "🎤 先分离人声";

  $("btnRunTranscribe").disabled = !hasAudio || app.audioBusy;
  $("btnRunTranscribe").textContent = (isVocalMode && matched) ? "✨ 用已分离人声转写" : "✨ 开始转写";

  if (isVocalMode) {
    $("audioFooterHint").textContent = matched
      ? "人声已就绪：可先点「▶ 分离人声」试听效果，转写将自动复用缓存"
      : "可先点「🎤 先分离人声」试听分离效果，满意后再转写（不重复耗时）";
  } else {
    $("audioFooterHint").textContent = "完成后自动生成 8 音地砖，可在顶栏「导出」保存 .mid";
  }

  const statusEl = $("audioPreviewStatus");
  const rng = $("rngAudioPreview");
  const clipDur = hasAudio ? Math.max(0, app.audioClipEnd - app.audioClipStart) : 0;

  if (app.previewPlaying) {
    rng.disabled = false;
    if (app.previewKind === "vocals") {
      statusEl.textContent = "试听中：分离纯人声（点「▶ 原片段」可无缝 A/B 对比）";
      statusEl.className = "preview-status-tag playing-vocal";
    } else {
      statusEl.textContent = hasVocal
        ? "试听中：原音频片段（点「▶ 分离人声」可无缝 A/B 对比）"
        : "试听中：原音频片段";
      statusEl.className = "preview-status-tag playing-orig";
    }
  } else {
    rng.disabled = true;
    rng.value = "0";
    if (!hasAudio) {
      statusEl.textContent = "选择音频后可试听原片段或先分离人声";
      statusEl.className = "preview-status-tag";
      $("audioPreviewTime").textContent = "00:00.0 / 00:00.0";
    } else if (hasVocal) {
      const rangeStr = `${app.vocalView.start_sec.toFixed(1)}~${app.vocalView.end_sec.toFixed(1)}s`;
      statusEl.textContent = matched
        ? `人声已分离 (${rangeStr}) · 可点击试听对比`
        : `已缓存分离人声 (${rangeStr}) · 选区已变`;
      statusEl.className = "preview-status-tag ready";
      $("audioPreviewTime").textContent = `00:00.0 / ${fmtTime(app.vocalView.duration_sec)}`;
    } else {
      statusEl.textContent = isVocalMode ? "点击「先分离人声」可先预览人声剥离效果" : "点击「▶ 原片段」可确认截取位置";
      statusEl.className = "preview-status-tag";
      $("audioPreviewTime").textContent = `00:00.0 / ${fmtTime(clipDur)}`;
    }
  }
}

async function openAudioStudioModal() {
  $("audioModal").classList.remove("hidden");
  try {
    const st = await invoke("get_model_status");
    const badge = $("audioModelBadge");
    if (st.ort_ready && st.basic_pitch_ready && st.vocal_mdx_ready) {
      badge.textContent = "本地 AI 就绪：Basic Pitch ✓ · UVR 人声分离 ✓";
      badge.className = "pill pill-ok-sm";
    } else {
      const miss = [];
      if (!st.ort_ready) miss.push("onnxruntime.dll");
      if (!st.basic_pitch_ready) miss.push("basic_pitch_nmp.onnx");
      if (!st.vocal_mdx_ready) miss.push("UVR-MDX-NET-Voc_FT.onnx");
      badge.textContent = `缺少模型：${miss.join(", ")}`;
      badge.className = "pill pill-warn";
    }
    if (app.audioInfo) {
      const vv = await invoke("get_vocal_separation_view");
      app.vocalView = vv || null;
    }
  } catch (_) {}
  updateAudioStudioUI();
  requestAnimationFrame(() => renderWaveCanvas());
}

function closeAudioStudioModal() {
  stopAudioSourcePreview();
  $("audioModal").classList.add("hidden");
}

function applyLoadedAudioView(view) {
  app.audioInfo = view;
  app.vocalView = null;
  app.waveViewMode = "overlay";
  app.audioClipStart = 0;
  // Default select first 30s (or full clip if <= 35s) for fast, crisp chorus transcription
  app.audioClipEnd = view.duration_sec <= 35 ? view.duration_sec : 30.0;
  $("audioFilePill").textContent = `${view.name} · ${fmtTime(view.duration_sec)}`;
  $("audioFilePill").title = `${view.name} · 总长 ${fmtTime(view.duration_sec)}`;
  $("inpAudioStart").max = view.duration_sec.toFixed(1);
  $("inpAudioEnd").max = view.duration_sec.toFixed(1);
  $("inpAudioStart").value = app.audioClipStart.toFixed(1);
  $("inpAudioEnd").value = app.audioClipEnd.toFixed(1);
  $("audioClipDur").textContent = `已选 ${(app.audioClipEnd - app.audioClipStart).toFixed(1)}s`;
  $("transcribeProgWrap").classList.add("hidden");
  updateAudioStudioUI();
  renderWaveCanvas();
}

function renderWaveCanvas() {
  const canvas = $("waveCanvas");
  if (!canvas || $("audioModal").classList.contains("hidden")) return;
  const { ctx, w, h } = setupHiDPI(canvas);
  const dark = document.documentElement.getAttribute("data-theme") === "dark";
  ctx.clearRect(0, 0, w, h);
  ctx.fillStyle = getCss("--canvas-bg");
  ctx.fillRect(0, 0, w, h);

  const info = app.audioInfo;
  if (!info || !info.peaks?.length) {
    ctx.fillStyle = getCss("--text-muted");
    ctx.font = "13px 'Microsoft YaHei UI', sans-serif";
    ctx.textAlign = "center";
    ctx.textBaseline = "middle";
    ctx.fillText("点击上方「选择音频」或直接把 MP3 拖入窗口", w / 2, h / 2);
    return;
  }

  const padL = 10, padR = 10;
  const innerW = Math.max(10, w - padL - padR);
  const dur = Math.max(0.1, info.duration_sec);
  const secToX = (s) => padL + Math.max(0, Math.min(1, s / dur)) * innerW;

  const lx = secToX(app.audioClipStart);
  const rx = secToX(app.audioClipEnd);
  const midY = h / 2;

  // Center hairline
  ctx.strokeStyle = dark ? "rgba(148,163,184,0.14)" : "rgba(100,116,139,0.2)";
  ctx.beginPath();
  ctx.moveTo(padL, midY);
  ctx.lineTo(padL + innerW, midY);
  ctx.stroke();

  const hasVocal = !!(app.vocalView && app.vocalView.peaks?.length);
  const showOrig = !hasVocal || app.waveViewMode !== "vocals";
  const showVocal = hasVocal && app.waveViewMode !== "original";

  // 1. Original waveform bars
  if (showOrig) {
    const peaks = info.peaks;
    const barStep = innerW / peaks.length;
    const barW = Math.max(1.2, barStep * 0.72);
    for (let i = 0; i < peaks.length; i++) {
      const x = padL + i * barStep;
      const bh = Math.max(2, peaks[i] * (h - 22));
      const inside = x >= lx && x <= rx;
      if (inside && showVocal) {
        ctx.fillStyle = dark ? "rgba(139, 110, 255, 0.34)" : "rgba(124, 92, 255, 0.28)";
      } else {
        ctx.fillStyle = inside ? "#8b6eff" : (dark ? "rgba(148,163,184,0.28)" : "rgba(148,163,184,0.5)");
      }
      drawRoundRect(ctx, x, midY - bh / 2, barW, bh, 1);
      ctx.fill();
    }
  }

  // 2. Separated vocal waveform bars (crisp emerald mapped onto its exact time range)
  if (showVocal) {
    const vv = app.vocalView;
    const vx0 = secToX(vv.start_sec);
    const vx1 = secToX(vv.end_sec);
    const vw = Math.max(4, vx1 - vx0);
    const vpeaks = vv.peaks;
    const step = vw / vpeaks.length;
    const bw = Math.max(1.2, step * 0.74);

    // Subtle emerald tint behind separated range
    ctx.fillStyle = dark ? "rgba(16, 185, 129, 0.10)" : "rgba(16, 185, 129, 0.08)";
    ctx.fillRect(vx0, 0, vw, h);

    ctx.fillStyle = "#10b981";
    for (let i = 0; i < vpeaks.length; i++) {
      const x = vx0 + i * step;
      const bh = Math.max(1.5, vpeaks[i] * (h - 22));
      drawRoundRect(ctx, x, midY - bh / 2, bw, bh, 1);
      ctx.fill();
    }
  }

  // Dim outside current selection
  ctx.fillStyle = dark ? "rgba(4,8,18,0.54)" : "rgba(15,23,42,0.14)";
  if (lx > padL) ctx.fillRect(padL, 0, lx - padL, h);
  if (rx < padL + innerW) ctx.fillRect(rx, 0, padL + innerW - rx, h);

  // Selection frame + handles
  ctx.fillStyle = "rgba(124, 92, 255, 0.09)";
  ctx.fillRect(lx, 0, Math.max(2, rx - lx), h);
  ctx.strokeStyle = "#7c5cff";
  ctx.lineWidth = 2;
  ctx.strokeRect(lx, 1, Math.max(2, rx - lx), h - 2);

  for (const hx of [lx, rx]) {
    ctx.fillStyle = "#7c5cff";
    drawRoundRect(ctx, hx - 4.5, 10, 9, h - 20, 4);
    ctx.fill();
    ctx.strokeStyle = "#ffffff";
    ctx.lineWidth = 1.2;
    ctx.stroke();
  }

  // 3. Live Preview Playhead Needle
  if (app.previewPlaying) {
    const absSec = app.previewClipStart + currentAudioPreviewSec();
    const px = secToX(absSec);
    ctx.save();
    ctx.strokeStyle = app.previewKind === "vocals" ? "#10b981" : "#3b82f6";
    ctx.lineWidth = 2.2;
    ctx.beginPath();
    ctx.moveTo(px, 0);
    ctx.lineTo(px, h);
    ctx.stroke();
    ctx.fillStyle = app.previewKind === "vocals" ? "#10b981" : "#3b82f6";
    ctx.beginPath();
    ctx.arc(px, 7, 4, 0, Math.PI * 2);
    ctx.fill();
    ctx.restore();
  }
}

function wireAudioStudioEvents() {
  $("btnPickAudio").addEventListener("click", async () => {
    try {
      stopAudioSourcePreview();
      const view = await invoke("open_audio_dialog");
      if (view) applyLoadedAudioView(view);
    } catch (e) { showToast(`解码音频失败: ${e}`); }
  });

  const setAiMode = (mode) => {
    app.audioAiMode = mode;
    $("cardModePiano").classList.toggle("active", mode === "piano");
    $("cardModeVocal").classList.toggle("active", mode === "vocal_melody");
    if (mode === "vocal_melody") {
      $("inpOnsetThresh").value = "0.42";
      $("inpFrameThresh").value = "0.28";
      $("inpMinNoteMs").value = "90";
    } else {
      $("inpOnsetThresh").value = "0.48";
      $("inpFrameThresh").value = "0.30";
      $("inpMinNoteMs").value = "65";
    }
    updateAudioStudioUI();
  };
  $("cardModePiano").addEventListener("click", () => setAiMode("piano"));
  $("cardModeVocal").addEventListener("click", () => setAiMode("vocal_melody"));

  $("waveViewSwitch").querySelectorAll("button").forEach((btn) => {
    btn.addEventListener("click", () => {
      app.waveViewMode = btn.dataset.waveview;
      updateAudioStudioUI();
      renderWaveCanvas();
    });
  });

  const syncAudioInputs = () => {
    if (!app.audioInfo) return;
    const dur = app.audioInfo.duration_sec;
    app.audioClipStart = Math.max(0, Math.min(dur - 0.5, Number($("inpAudioStart").value) || 0));
    app.audioClipEnd = Math.max(app.audioClipStart + 0.5, Math.min(dur, Number($("inpAudioEnd").value) || dur));
    $("inpAudioStart").value = app.audioClipStart.toFixed(1);
    $("inpAudioEnd").value = app.audioClipEnd.toFixed(1);
    $("audioClipDur").textContent = `已选 ${(app.audioClipEnd - app.audioClipStart).toFixed(1)}s`;
    updateAudioStudioUI();
    renderWaveCanvas();
  };
  $("inpAudioStart").addEventListener("change", syncAudioInputs);
  $("inpAudioEnd").addEventListener("change", syncAudioInputs);

  const playSource = async (useVocals) => {
    const targetKind = useVocals ? "vocals" : "original";
    if (app.previewPlaying && app.previewKind === targetKind) {
      stopAudioSourcePreview();
      return;
    }

    // Seamless A/B comparison: preserve playback timestamp when switching between original and vocals!
    let targetOffset = 0;
    const clipStart = useVocals && app.vocalView ? app.vocalView.start_sec : app.audioClipStart;
    if (app.previewPlaying && app.previewKind !== targetKind) {
      const curAbsSec = app.previewClipStart + currentAudioPreviewSec();
      const rel = curAbsSec - clipStart;
      if (rel > 0.05) targetOffset = rel;
    }

    stopPlayback(true);
    stopAudioSourcePreview();
    try {
      const resp = await invoke("render_audio_source_preview", {
        startSec: app.audioClipStart,
        endSec: app.audioClipEnd,
        useVocals,
      });
      if (!resp.wav_base64) return;
      const buf = await decodeBase64Wav(resp.wav_base64);
      const offset = targetOffset < Math.max(0, buf.duration - 0.15) ? targetOffset : 0;
      startAudioPreviewBuffer(buf, targetKind, clipStart, offset);
    } catch (e) { showToast(`试听失败: ${e}`); }
  };
  $("btnPlayAudioClip").addEventListener("click", () => playSource(false));
  $("btnPlayVocalClip").addEventListener("click", () => playSource(true));
  $("btnStopAudioPreview").addEventListener("click", stopAudioSourcePreview);

  $("rngAudioPreview").addEventListener("pointerdown", () => { app.scrubbingAudioPreview = true; });
  $("rngAudioPreview").addEventListener("pointerup", () => {
    app.scrubbingAudioPreview = false;
    if (app.previewPlaying && app.previewBuffer && app.previewDuration > 0) {
      const targetSec = (Number($("rngAudioPreview").value) / 1000) * app.previewDuration;
      startAudioPreviewBuffer(app.previewBuffer, app.previewKind, app.previewClipStart, targetSec);
    }
  });

  $("btnExportVocalsWav").addEventListener("click", async () => {
    try {
      const saved = await invoke("export_vocals_wav_dialog");
      if (saved) showToast("分离人声音频 (.wav) 已导出");
    } catch (e) { showToast(`导出人声失败: ${e}`); }
  });

  // Waveform canvas drag trimming
  const waveCvs = $("waveCanvas");
  const waveXToSec = (x, w) => {
    const dur = app.audioInfo?.duration_sec || 0;
    return Math.max(0, Math.min(1, (x - 10) / Math.max(1, w - 20))) * dur;
  };
  const waveSecToX = (s, w) => 10 + Math.max(0, Math.min(1, s / Math.max(0.1, app.audioInfo?.duration_sec || 1))) * (w - 20);

  waveCvs.addEventListener("pointerdown", (e) => {
    if (!app.audioInfo) return;
    const rect = waveCvs.getBoundingClientRect();
    const x = e.clientX - rect.left;
    const lx = waveSecToX(app.audioClipStart, rect.width);
    const rx = waveSecToX(app.audioClipEnd, rect.width);
    const sec = waveXToSec(x, rect.width);
    let mode = null;
    if (Math.abs(x - lx) <= 10) mode = "left";
    else if (Math.abs(x - rx) <= 10) mode = "right";
    else if (x > lx + 10 && x < rx - 10) mode = "move";
    else {
      mode = sec < app.audioClipStart ? "left" : "right";
      if (mode === "left") app.audioClipStart = sec;
      else app.audioClipEnd = sec;
    }
    app.waveDrag = { mode, anchorSec: sec, origS: app.audioClipStart, origE: app.audioClipEnd };
    waveCvs.setPointerCapture(e.pointerId);
    $("inpAudioStart").value = app.audioClipStart.toFixed(1);
    $("inpAudioEnd").value = app.audioClipEnd.toFixed(1);
    $("audioClipDur").textContent = `已选 ${(app.audioClipEnd - app.audioClipStart).toFixed(1)}s`;
    updateAudioStudioUI();
    renderWaveCanvas();
  });

  waveCvs.addEventListener("pointermove", (e) => {
    if (!app.audioInfo) return;
    const rect = waveCvs.getBoundingClientRect();
    const x = e.clientX - rect.left;
    const dur = app.audioInfo.duration_sec;
    if (!app.waveDrag) {
      const lx = waveSecToX(app.audioClipStart, rect.width);
      const rx = waveSecToX(app.audioClipEnd, rect.width);
      waveCvs.style.cursor = (Math.abs(x - lx) <= 10 || Math.abs(x - rx) <= 10)
        ? "ew-resize" : (x > lx && x < rx ? "grab" : "pointer");
      return;
    }
    const sec = waveXToSec(x, rect.width);
    const minSpan = Math.min(1.0, dur);
    if (app.waveDrag.mode === "left") {
      app.audioClipStart = Math.max(0, Math.min(sec, app.audioClipEnd - minSpan));
    } else if (app.waveDrag.mode === "right") {
      app.audioClipEnd = Math.min(dur, Math.max(sec, app.audioClipStart + minSpan));
    } else {
      const span = app.waveDrag.origE - app.waveDrag.origS;
      const ns = Math.max(0, Math.min(dur - span, app.waveDrag.origS + (sec - app.waveDrag.anchorSec)));
      app.audioClipStart = ns;
      app.audioClipEnd = ns + span;
    }
    $("inpAudioStart").value = app.audioClipStart.toFixed(1);
    $("inpAudioEnd").value = app.audioClipEnd.toFixed(1);
    $("audioClipDur").textContent = `已选 ${(app.audioClipEnd - app.audioClipStart).toFixed(1)}s`;
    updateAudioStudioUI();
    renderWaveCanvas();
  });

  waveCvs.addEventListener("pointerup", () => { app.waveDrag = null; });

  // Standalone Step 1: Separate Vocals Only (for immediate preview & A/B comparison!)
  $("btnSeparateVocals").addEventListener("click", async () => {
    if (!app.audioInfo || app.audioBusy) return;
    stopPlayback(true);
    stopAudioSourcePreview();
    app.audioBusy = true;
    $("btnPickAudio").disabled = true;
    $("btnCloseAudioModal").disabled = true;
    updateAudioStudioUI();
    $("transcribeProgWrap").classList.remove("hidden");
    $("aiProgText").textContent = "正在启动 UVR 人声分离引擎...";
    $("aiProgPct").textContent = "2%";
    $("aiProgFill").style.width = "2%";

    try {
      const view = await invoke("separate_loaded_audio_vocals", {
        startSec: app.audioClipStart,
        endSec: app.audioClipEnd,
      });
      app.vocalView = view;
      app.waveViewMode = "overlay";
      app.audioInfo.has_isolated_vocals = true;
      showToast("人声分离完成！点击「▶ 分离人声」即可试听对比");
    } catch (e) {
      showToast(`人声分离失败: ${e}`);
      $("aiProgText").textContent = `失败：${e}`;
    } finally {
      app.audioBusy = false;
      $("btnPickAudio").disabled = false;
      $("btnCloseAudioModal").disabled = false;
      updateAudioStudioUI();
      renderWaveCanvas();
    }
  });

  // Run AI Transcription! (Automatically reuses separated vocal cache if range matches!)
  $("btnRunTranscribe").addEventListener("click", async () => {
    if (!app.audioInfo || app.audioBusy) return;
    stopPlayback(true);
    stopAudioSourcePreview();
    app.audioBusy = true;
    $("btnPickAudio").disabled = true;
    $("btnCloseAudioModal").disabled = true;
    updateAudioStudioUI();
    $("transcribeProgWrap").classList.remove("hidden");
    $("aiProgText").textContent = "正在启动本地 AI 引擎...";
    $("aiProgPct").textContent = "2%";
    $("aiProgFill").style.width = "2%";

    const bpmRaw = $("inpOverrideBpm").value.trim();
    const options = {
      start_sec: app.audioClipStart,
      end_sec: app.audioClipEnd,
      mode: app.audioAiMode,
      onset_threshold: Number($("inpOnsetThresh").value) || 0.45,
      frame_threshold: Number($("inpFrameThresh").value) || 0.30,
      min_note_ms: Number($("inpMinNoteMs").value) || 70,
      override_bpm: bpmRaw ? Number(bpmRaw) : null,
    };

    try {
      const nextState = await invoke("transcribe_loaded_audio", { options });
      applyState(nextState, false);
      if (nextState.has_isolated_vocals) {
        app.audioInfo.has_isolated_vocals = true;
        try {
          app.vocalView = await invoke("get_vocal_separation_view");
        } catch (_) {}
      }
      closeAudioStudioModal();
      const noteCnt = nextState.song?.tracks?.[0]?.note_count || 0;
      const bpm = nextState.song?.primary_bpm?.toFixed(0) || "--";
      showToast(`AI 转写完成（识别 ${noteCnt} 音 · 估算 ${bpm} BPM），已自动生成 8 音地砖！`);
    } catch (e) {
      showToast(`AI 转写失败: ${e}`);
      $("aiProgText").textContent = `失败：${e}`;
    } finally {
      app.audioBusy = false;
      $("btnPickAudio").disabled = false;
      $("btnCloseAudioModal").disabled = false;
      updateAudioStudioUI();
    }
  });
}

// ======================================================================
// Settings, Theme Sync & GitHub Update Checker
// ======================================================================
function setTheme(theme) {
  document.documentElement.setAttribute("data-theme", theme);
  $("btnTheme").textContent = theme === "dark" ? "☀" : "🌙";
  $("btnSetThemeLight").classList.toggle("active", theme !== "dark");
  $("btnSetThemeDark").classList.toggle("active", theme === "dark");
  renderAllCanvases();
}

async function openSettingsModal() {
  $("settingsModal").classList.remove("hidden");
  const curTheme = document.documentElement.getAttribute("data-theme") || "light";
  $("btnSetThemeLight").classList.toggle("active", curTheme !== "dark");
  $("btnSetThemeDark").classList.toggle("active", curTheme === "dark");
  $("selSettingsLabelMode").value = app.labelMode;
  $("chkSettingsExpandTrim").checked = app.trimExpanded;

  try {
    const info = await invoke("get_app_info");
    app.appInfo = info;
    $("settingsVerPill").textContent = `v${info.version}`;
    $("settingsAboutFoot").textContent = `${info.name} v${info.version} · 星布谷地音乐地砖转换器 · MIT License · Rust + Tauri 2`;
    const ms = info.model_status;
    if (ms.ort_ready && ms.basic_pitch_ready && ms.vocal_mdx_ready) {
      $("settingsModelStatus").textContent = "已就绪 (Basic Pitch ✓ · UVR ✓)";
    } else {
      const miss = [];
      if (!ms.ort_ready) miss.push("onnxruntime.dll");
      if (!ms.basic_pitch_ready) miss.push("Basic Pitch");
      if (!ms.vocal_mdx_ready) miss.push("UVR");
      $("settingsModelStatus").textContent = `缺少：${miss.join(", ")}`;
    }
  } catch (_) {}
}

async function runCheckGithubUpdate() {
  const btn = $("btnCheckUpdate");
  const box = $("updateStatusBox");
  const txt = $("updateStatusText");
  const dlBtn = $("btnOpenReleasePage");

  btn.disabled = true;
  btn.textContent = "⏳ 检查中...";
  dlBtn.classList.add("hidden");
  box.className = "update-box";
  txt.textContent = "正在连接 GitHub 获取最新 Release 信息...";

  try {
    const res = await invoke("check_github_update");
    app.latestReleaseUrl = res.release_url;
    if (res.has_update) {
      box.className = "update-box has-update";
      txt.textContent = `发现新版本 v${res.latest_version}（当前 v${res.current_version}）：${res.release_name}`;
      dlBtn.classList.remove("hidden");
    } else {
      box.className = "update-box up-to-date";
      txt.textContent = `已是最新版本 ✓（当前 v${res.current_version} · 线上最新 v${res.latest_version}）`;
    }
  } catch (e) {
    box.className = "update-box has-error";
    txt.textContent = String(e);
  } finally {
    btn.disabled = false;
    btn.textContent = "🔄 检查更新";
  }
}

// ======================================================================
// Bootstrap
// ======================================================================
window.addEventListener("DOMContentLoaded", async () => {
  wireEvents();
  try {
    const initial = await invoke("load_sample_song", { sampleId: "ode" });
    applyState(initial, false);
  } catch (e) {
    showToast(`初始化失败: ${e}`);
  }
});
