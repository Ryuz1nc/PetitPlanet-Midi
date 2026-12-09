# 星布谷地 · 音乐地砖 MIDI / MP3 转换器

一款专为《星布谷地》（Petit Planet）音乐地砖玩法打造的 **Rust + Tauri 2** 原生桌面工具。  
支持将 **MIDI 文件**、**纯钢琴 MP3** 或 **普通流行歌曲 MP3** 转换为游戏内可用的 8 音（`Do ~ Do'`）地砖铺设蓝图，并内置实时踩砖对比试听与画布局部微调。

---

## 核心特性

- **实测双档移速 + 节拍对齐变速**
  - 内置游戏内实测移动速度：**走路**（`3.85 s / 20 格`，约 `5.19 格/秒`）与 **跑步**（`2.70 s / 20 格`，约 `7.41 格/秒`）。
  - 自动匹配最接近原曲 BPM 的每拍格数，严格按节拍网格量化，彻底消除节奏抽搐；支持原曲同步变速 1:1 听感对照。
- **支持半格摆放（`0.5` 格精度）**
  - 还原游戏内砖与砖之间可间隔 `0.5 / 1.5` 等半格摆放的机制，同排严格保证 `1` 格物理宽度不重叠，画布清晰标注半格参考线与 `空 0.5 格` / `空 1.5 格` 气泡。
- **单直线 & 双列并排踩双音**
  - **单直线模式**：1 格宽单音直跑道。
  - **双列踩双音模式**：2 格宽并排跑道（主排旋律 + 副排和声），玩家沿中间橙色接缝直行触发双音；支持和弦双音还原与**缺失黑键相邻双白键模拟**（例如 `#F → Fa + Sol`）。
- **8 音自动最佳移调 & 响度主旋律提取**
  - 自动搜索全局最佳移调半音数，最大化命中 `Do, Re, Mi, Fa, Sol, La, Ti, Do'` 8 个自然音。
  - 默认按响度（力度）提取主旋律，附带 **Otsu 自动测阈值**、**Viterbi 声部追踪智能提取**、八度折叠与黑键吸附策略。
- **本地离线 AI：MP3 / WAV / FLAC 转 MIDI**
  - **纯钢琴 / 乐器模式**：集成 Spotify 官方 **Basic Pitch** ONNX 模型直接转写多音与和弦。
  - **普通歌曲人声主旋律模式**：先用 UVR **MDX-Net Vocal FT** 分离纯人声剔除鼓点伴奏，再经人声平滑后处理抽出单音主旋律，支持单独试听分离后的人声与导出标准 `.mid` 文件。
- **画布局部手动微调 & 快捷工作流**
  - 支持直接拖入 `.mid` / `.mp3`、迷你钢琴卷帘片段剪辑、无闪烁全轨缩略进度条、画布右键菜单与数字键直接改音、60 步撤销重做、晴空亮色 / 星夜深色双主题，以及 2x 高清蓝图 PNG 与文本铺设表导出。
- **纯净还原游戏地砖音色**
  - 纯 Rust 物理建模的温润空灵地砖合成器，零环境杂音，干爽耐听。

---

## 快速使用（免安装）

1. 前往本仓库右侧的 **[Releases](../../releases)** 页面，下载 `xingbu-midi-tiles-v1.0.0-win64.zip`。
2. 解压到任意文件夹（保持 `xingbu-midi-tiles.exe`、`WebView2Loader.dll`、`onnxruntime.dll` 与 `models/` 在同一目录）。
3. 双击运行 **`xingbu-midi-tiles.exe`** 即可使用（Windows 10 / 11 自带 WebView2，无需安装 Python 或其他运行环境）。

---

## 常用快捷键（软件内按 `F1` 随时查看）

| 快捷键 | 功能 |
| --- | --- |
| `Space` | 播放 / 暂停 踩砖模拟效果 |
| `Shift + Space` | 播放 / 暂停 原 MIDI 片段 |
| `Enter` | 从当前选中格位开始试听踩砖 |
| `Esc` | 停止播放 / 取消当前选中 |
| `1 ~ 8` | 在选中格位放置或改为 `Do ~ Do'` 并试音 |
| `Delete / Backspace` | 删除选中地砖 |
| `← / →` | 移动选中格位（`Shift+←/→` 跳至相邻砖；`Alt+←/→` 微移半格） |
| `↑ / ↓` | 单直线升降音阶；双列切换主排 / 副排（`Alt+↑/↓` 调音） |
| `+ / -` | 插入 / 删除一个空步（后方地砖整体平移） |
| `Ctrl + Z / Ctrl + Y` | 撤销 / 重做（最多 60 步） |
| `Ctrl + O / Ctrl + S / Ctrl + C` | 打开 MIDI / 导出蓝图 PNG / 复制文本谱 |

---

## 从源码编译

环境要求：Rust (`stable-x86_64-pc-windows-gnu` 或 `msvc`) + Windows WebView2 Runtime。

```powershell
cargo test
cargo build --release
```

如需启用本地 AI 音频转 MIDI 功能，将以下文件放置于可执行文件同目录及 `models/` 子目录即可：
- `onnxruntime.dll`（ONNX Runtime v1.22.0 Win64）
- `models/basic_pitch_nmp.onnx`（Spotify Basic Pitch ONNX）
- `models/UVR-MDX-NET-Voc_FT.onnx`（UVR MDX-Net Vocal FT ONNX）

---

## 开源致谢

- [Tauri](https://tauri.app/) & [midly](https://github.com/kozdra/midly) & [Symphonia](https://github.com/pdeljanov/Symphonia) & [ort](https://ort.pyke.io/)
- [Spotify Basic Pitch](https://github.com/spotify/basic-pitch)（Apache-2.0）
- [Ultimate Vocal Remover / MDX-Net](https://github.com/Anjok07/ultimatevocalremovergui)（MIT）
