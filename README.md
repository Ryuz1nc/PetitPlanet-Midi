<div align="center">

<img src="icons/icon.png" alt="PetitPlanet-Midi Icon" width="120" height="120" />

# PetitPlanet-Midi
### 《星布谷地》音乐地砖 MIDI / MP3 智能转换器

**把任意 MIDI、纯钢琴曲或流行歌 MP3，一键变成《星布谷地》游戏内可走可跑的 8 音音乐地砖铺设蓝图**

<p>
  <a href="https://github.com/Ryuz1nc/PetitPlanet-Midi/releases/latest">
    <img src="https://img.shields.io/github/v/release/Ryuz1nc/PetitPlanet-Midi?style=for-the-badge&color=E58B8B&label=Release" alt="Latest Release" />
  </a>
  <a href="https://github.com/Ryuz1nc/PetitPlanet-Midi/releases">
    <img src="https://img.shields.io/github/downloads/Ryuz1nc/PetitPlanet-Midi/total?style=for-the-badge&color=78B2DF&label=Downloads" alt="Downloads" />
  </a>
  <img src="https://img.shields.io/badge/Platform-Windows%2010%2F11-74B88A?style=for-the-badge&logo=windows" alt="Platform" />
  <img src="https://img.shields.io/badge/Rust-Tauri%202%20%2B%20ONNX-9586C9?style=for-the-badge&logo=rust" alt="Rust + Tauri 2" />
  <a href="LICENSE">
    <img src="https://img.shields.io/github/license/Ryuz1nc/PetitPlanet-Midi?style=for-the-badge&color=F5CE62&label=License" alt="MIT License" />
  </a>
</p>

<p>
  <a href="#-特色功能">特色功能</a> ·
  <a href="#-核心特性">核心特性</a> ·
  <a href="#-安装方法">安装方法</a> ·
  <a href="#-快捷键一览">快捷键一览</a> ·
  <a href="#-从源码编译">从源码编译</a> ·
  <a href="#-开源致谢">开源致谢</a>
</p>

</div>

---

## ✨ 特色功能

> 专为《星布谷地》（Petit Planet）8 音音乐地砖玩法深度定制——从游戏内实测步速、半格摆放、双列接缝踩双音，到复杂单轨 MIDI 的 1 八度无损框选与离线 AI 音频转 MIDI，一站式打通「选歌 → 拆旋律 → 试听微调 → 照图摆砖」全流程。

<table>
  <tr>
    <td width="50%" valign="top">
      <h3>🏃 实测两档移速 + 半格精度</h3>
      内置游戏内实测移动速度：<b>走路</b>（<code>3.85 s / 20 格</code>）与 <b>跑步</b>（<code>2.70 s / 20 格</code>），自动匹配节拍变速，还原 <code>0.5</code> 半格间隔摆放机制，彻底告别节奏抽搐。
    </td>
    <td width="50%" valign="top">
      <h3>🎹 2D 钢琴卷帘 1 八度无损框选</h3>
      面对 Animenz 等复杂单轨钢琴改编谱，可直接上下拖动音域线或一键点 <b>「🎯 1八度框」</b> 框出 12 半音内的主旋律带，瞬间切掉高低音伴奏，近似无损迁入游戏 8 音地砖。
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <h3>🎤 本地离线 AI：MP3 转 MIDI + 人声预览</h3>
      内置 <b>UVR MDX-Net</b> 人声分离与 <b>Spotify Basic Pitch</b> 音符识别模型，支持先独立分离人声、<b>无缝 A/B 对比试听</b>、叠加查看人声波形与导出立体声 WAV，再复用缓存秒转 MIDI。
    </td>
    <td width="50%" valign="top">
      <h3>👣 双列并排踩双音（和声 & 黑键模拟）</h3>
      利用游戏内站在两列地砖接缝中间可同时触发双音的机制，支持保留和声伴奏，并可用相邻双白键模拟缺失半音黑键（如 <code>#F → Fa + Sol</code>）。
    </td>
  </tr>
</table>

### 🎨 游戏同款 8 音地砖色卡
应用内所有画布地砖、缩略进度条、试听按键与导出的蓝图 PNG 均与游戏内实拍颜色一一对应，摆砖找色一眼定位：

| 唱名 | 简谱 | 音名 | 游戏地砖色系 | 色值 |
| :---: | :---: | :---: | :--- | :---: |
| **`Do`** | `1` | `C4` | 樱花粉紫 | `#D589B8` |
| **`Re`** | `2` | `D4` | 薰衣草紫 | `#9586C9` |
| **`Mi`** | `3` | `E4` | 天空粉蓝 | `#78B2DF` |
| **`Fa`** | `4` | `F4` | 薄荷草绿 | `#74B88A` |
| **`Sol`** | `5` | `G4` | 嫩芽黄绿 | `#C7CE6B` |
| **`La`** | `6` | `A4` | 奶油香槟 | `#DFD7A6` |
| **`Ti`** | `7` | `B4` | 暖阳金黄 | `#F5CE62` |
| **`Do'`** | `1̇` | `C5` | 珊瑚粉红 | `#E58B8B` |

---

## 🚀 核心特性

- **节拍对齐变速与 1:1 听感对照**
  - 自动推荐最接近原曲 BPM 的每拍格数（支持 `1 / 1.5 / 2 / 2.5 / 3 / 3.5 / 4 / 5 / 6 / 8` 格/拍），支持原曲同步变速试听与踩砖模拟随时切换对照。
- **半格摆放与物理防重叠校验**
  - 允许 `0.5 / 1.5` 等半格间隔，同时严格遵守每块地砖占据 `1.0` 格物理宽度的游戏规则，自动标出空步气泡与同格碰撞提示。
- **2D 音域裁剪 + 智能主旋律提取**
  - 默认展开高清钢琴卷帘，支持 **`🔍 聚焦片段`**、`Ctrl + 滚轮` 缩放、外置手柄防误触拖动、**`▲/▼`** 半音微调音域，以及 **Viterbi 智能主旋律提取 / 滤伴奏 / 滤大跳 / 最响音 / Otsu 自动力度阈值**。
- **离线 AI 音频工作台（纯钢琴 & 普通歌曲双模式）**
  - **纯钢琴 / 器乐模式**：Basic Pitch 直接识别多音与和弦，极速出谱。
  - **普通歌曲模式**：UVR 人声分离剥离鼓点与伴奏 → 无缝 A/B 预览与波形叠加 → 缓存复用快速抽出单音人声主旋律，支持导出标准 `.mid` 与分离纯人声 `.wav`。
- **纯净地砖音色与画布局部微调**
  - 纯 Rust 物理建模的干爽温润地砖合成器，无杂音、无刺耳混响；画布支持点击试音、右键菜单、数字键 `1~8` 改音、微移半格、增删空步与 60 步撤销/重做。
- **多格式导出 & 内置设置中心**
  - 支持 2× 高清铺设蓝图 **PNG**、标准多轨 **`.mid`**、一键复制文本铺设表；内置晴空亮色 / 星夜深色双主题与 **⚙ 设置菜单**（支持一键联网检查 GitHub 最新版本）。

---

## 📦 安装方法

### 方式一：下载绿色免安装包（推荐）

1. 前往 **[GitHub Releases 最新版本页面](https://github.com/Ryuz1nc/PetitPlanet-Midi/releases/latest)**，下载 **`PetitPlanet-Midi-v1.1.0-win64.zip`**。
2. 将压缩包**完整解压**到任意文件夹，保持如下目录结构：
   ```text
   PetitPlanet-Midi/
   ├── PetitPlanet-Midi.exe             # 主程序（双击启动）
   ├── WebView2Loader.dll               # 界面运行库
   ├── onnxruntime.dll                  # 本地 AI 推理引擎
   ├── onnxruntime_providers_shared.dll
   └── models/
       ├── basic_pitch_nmp.onnx         # 音符识别模型
       └── UVR-MDX-NET-Voc_FT.onnx      # 人声分离模型
   ```
3. 双击运行 **`PetitPlanet-Midi.exe`** 即可使用（Windows 10 / 11 原生自带 WebView2，**无需安装 Python 或任何额外运行环境**）。

> [!TIP]
> 首次运行未签名的开源程序时，如果 Windows SmartScreen 弹出安全提示，点击「**更多信息 → 仍要运行**」即可。软件支持直接将 `.mid` / `.mp3` / `.wav` / `.flac` / `.m4a` 文件**拖入窗口**快速加载。

---

## ⌨ 快捷键一览

软件内可随时按 **`F1`** 打开快捷键速查表：

### 试听播放
| 快捷键 | 功能 |
| :--- | :--- |
| `Space` | 播放 / 暂停 踩砖效果（AI 音频窗口内则切换音频试听） |
| `Shift + Space` | 播放 / 暂停 原曲 MIDI 片段 |
| `Enter` | 从当前选中格位开始试听踩砖 |
| `Esc` | 停止播放 / 取消当前选中 / 关闭弹窗 |

### 画布微调
| 快捷键 | 功能 |
| :--- | :--- |
| `1 ~ 8` | 在选中格位放置或改为 `Do ~ Do'` 并即时试音 |
| `Delete` / `Backspace` | 删除选中地砖 |
| `←` / `→` | 移动选中格位（`Shift + ←/→` 跳至相邻地砖） |
| `Alt + ←/→` | 将选中地砖向左 / 向右微移半格（或 1 格） |
| `↑` / `↓` | 单直线模式升降音阶；双列模式切换主排 / 副排 |
| `Alt + ↑/↓` | 双列模式下微调当前格位音阶 |
| `+` / `-` | 插入 / 删除空步（后方地砖整体平移） |
| `Ctrl + Z` / `Ctrl + Y` | 撤销 / 重做（最多支持 60 步） |

### 文件与视图
| 快捷键 | 功能 |
| :--- | :--- |
| `Ctrl + O` | 打开本地 MIDI 文件 |
| `Ctrl + S` | 导出 2× 高清铺设蓝图 PNG |
| `Ctrl + C` | 复制文本铺设表到剪贴板 |
| `滚轮` / `Ctrl + 滚轮` | 跑道与卷帘水平平移 / 缩放 |

---

## 🛠 从源码编译

### 环境要求
- **Rust**（`stable-x86_64-pc-windows-gnu` 或 `x86_64-pc-windows-msvc`）
- **Windows WebView2 Runtime**（Windows 10 / 11 默认内置）

### 编译与测试命令

```powershell
# 1. 克隆仓库
git clone https://github.com/Ryuz1nc/PetitPlanet-Midi.git
cd PetitPlanet-Midi

# 2. 运行单元测试（包含音频合成、地砖转换与 ONNX 推理验证）
cargo test -- --nocapture

# 3. 编译 Release 可执行文件（输出至 target/release/PetitPlanet-Midi.exe）
cargo build --release
```

### 本地离线 AI 模型部署（可选）
如需启用「MP3 转 MIDI」与「人声分离预览」功能，将以下文件放置于编译后的 `PetitPlanet-Midi.exe` 同级目录及 `models/` 子目录中即可（亦可直接从 [Releases](https://github.com/Ryuz1nc/PetitPlanet-Midi/releases/latest) 压缩包内复用）：
- `onnxruntime.dll` & `onnxruntime_providers_shared.dll`（ONNX Runtime `v1.22.0` Win64）
- `models/basic_pitch_nmp.onnx`（Spotify Basic Pitch ONNX）
- `models/UVR-MDX-NET-Voc_FT.onnx`（UVR MDX-Net Vocal FT ONNX）

---

## 🙏 开源致谢

本项目的实现离不开以下优秀的开源项目与研究模型，谨致以诚挚感谢：

| 项目 / 模型 | 用途 | 开源协议 |
| :--- | :--- | :---: |
| [Tauri 2](https://tauri.app/) | 轻量级原生桌面应用框架 | MIT / Apache-2.0 |
| [midly](https://github.com/kozdra/midly) | 高性能纯 Rust 标准 MIDI 解析与导出 | MIT |
| [Symphonia](https://github.com/pdeljanov/Symphonia) | 纯 Rust 多格式音频解码器（MP3/WAV/FLAC/M4A/OGG） | MPL-2.0 |
| [ort](https://ort.pyke.io/) & [ONNX Runtime](https://onnxruntime.ai/) | Rust 动态绑定与本地 CPU AI 推理引擎 | MIT / Apache-2.0 |
| [RustFFT](https://github.com/ejmahler/RustFFT) | STFT / iSTFT 频谱变换计算 | MIT / Apache-2.0 |
| [Spotify Basic Pitch](https://github.com/spotify/basic-pitch) | 轻量级高精度音频转 MIDI 神经网络模型 | Apache-2.0 |
| [Ultimate Vocal Remover (MDX-Net)](https://github.com/Anjok07/ultimatevocalremovergui) | 高质量离线人声分离模型 `UVR-MDX-NET-Voc_FT` | MIT |

---

<div align="center">

如果这个工具帮你在《星布谷地》顺利铺出了喜欢的歌，欢迎点一颗 ⭐ **Star** 支持！  
发现 Bug 或有新点子，欢迎前往 [Issues](https://github.com/Ryuz1nc/PetitPlanet-Midi/issues) 反馈交流。

</div>
