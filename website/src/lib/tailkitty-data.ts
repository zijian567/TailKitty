export type Locale = "zh" | "en";

export type SpeciesId = "black-cat" | "orange-cat" | "cow-cat";

export type CoatPattern = "solid" | "tabby" | "piebald";

export type Direction8 =
  | "up-left"
  | "up"
  | "up-right"
  | "left"
  | "right"
  | "down-left"
  | "down"
  | "down-right";

export type ClipId =
  | "idle"
  | "walk"
  | "run"
  | "sit"
  | "loading"
  | "lie-down"
  | "sleep"
  | "wake-up"
  | "left-paw"
  | "right-paw"
  | "both-paws"
  | "spin-and-fall"
  | "purr-and-turn"
  | "stretch"
  | "meow"
  | "roll";

export type SoundItemId =
  | "click"
  | "scroll"
  | "drag"
  | "meow"
  | "purr"
  | "dizzy";

export type DocFileId =
  | "home"
  | "playground"
  | "species"
  | "audio"
  | "benchmarks"
  | "download";

export interface SwatchPreset {
  id: string;
  nameZh: string;
  nameEn: string;
  primary: string;
  eye: string;
  rimShade: string;
}

export interface SpeciesInfo {
  id: SpeciesId;
  nameZh: string;
  nameEn: string;
  coat: CoatPattern;
  coatLabelZh: string;
  coatLabelEn: string;
  taglineZh: string;
  taglineEn: string;
  voiceDescZh: string;
  voiceDescEn: string;
  vocalPitchFactor: number;
  defaultPrimary: string;
  defaultEye: string;
  defaultRimShade: string;
  mouthInterior: string;
  swatches: SwatchPreset[];
}

export const SPECIES_CATALOG: SpeciesInfo[] = [
  {
    id: "black-cat",
    nameZh: "黑猫",
    nameEn: "Black Cat",
    coat: "solid",
    coatLabelZh: "纯色墨羽 · 经典标杆",
    coatLabelEn: "Solid Coat · Classic Baseline",
    taglineZh: "高对比墨黑剪影与琥珀圆眼，第十轮逐帧校验实现 0/1,905 像素差异。",
    taglineEn:
      "Crisp ink-black silhouette with amber eyes; 0/1,905 pixel diff in round-10 frame parity.",
    voiceDescZh: "清脆中音 · 1.06× 音高",
    voiceDescEn: "Crisp mid-tone · 1.06× pitch",
    vocalPitchFactor: 1.06,
    defaultPrimary: "#050505",
    defaultEye: "#EAB73C",
    defaultRimShade: "#414141",
    mouthInterior: "#A32A38",
    swatches: [
      {
        id: "black-default",
        nameZh: "黑猫默认",
        nameEn: "Default",
        primary: "#050505",
        eye: "#EAB73C",
        rimShade: "#414141",
      },
      {
        id: "black-obsidian",
        nameZh: "暗夜黑曜",
        nameEn: "Obsidian",
        primary: "#17171B",
        eye: "#F6C445",
        rimShade: "#4B4B55",
      },
      {
        id: "black-cream",
        nameZh: "奶油雪团",
        nameEn: "Cream Milk",
        primary: "#F2E6D8",
        eye: "#3B78A6",
        rimShade: "#C5B49F",
      },
      {
        id: "black-smoky",
        nameZh: "雾灰蓝",
        nameEn: "Smoky Blue",
        primary: "#667385",
        eye: "#E9B949",
        rimShade: "#475261",
      },
      {
        id: "black-sakura",
        nameZh: "樱花团子",
        nameEn: "Sakura Mochi",
        primary: "#E9A8B8",
        eye: "#2F2430",
        rimShade: "#BE798B",
      },
    ],
  },
  {
    id: "orange-cat",
    nameZh: "橘猫",
    nameEn: "Orange Cat",
    coat: "tabby",
    coatLabelZh: "经典虎斑 · 环纹长尾",
    coatLabelEn: "Tabby Stripes · Ringed Tail",
    taglineZh: "自带额头 M 纹、背脊虎斑与环纹尾巴，叫声更温厚低沉。",
    taglineEn:
      "Procedural forehead stripes, tabby back bands, ringed tail, and a deeper voice.",
    voiceDescZh: "低沉暖音 · 0.91× 音高",
    voiceDescEn: "Warm deeper tone · 0.91× pitch",
    vocalPitchFactor: 0.91,
    defaultPrimary: "#F39739",
    defaultEye: "#236653",
    defaultRimShade: "#BD5B1C",
    mouthInterior: "#8E3240",
    swatches: [
      {
        id: "orange-default",
        nameZh: "橘猫默认",
        nameEn: "Default",
        primary: "#F39739",
        eye: "#236653",
        rimShade: "#BD5B1C",
      },
      {
        id: "orange-honey",
        nameZh: "蜂蜜金",
        nameEn: "Honey",
        primary: "#F7BA56",
        eye: "#385C75",
        rimShade: "#C58328",
      },
      {
        id: "orange-apricot",
        nameZh: "杏仁奶",
        nameEn: "Apricot",
        primary: "#FFDBAD",
        eye: "#327882",
        rimShade: "#CE9E68",
      },
      {
        id: "orange-cinnamon",
        nameZh: "肉桂棕",
        nameEn: "Cinnamon",
        primary: "#C77241",
        eye: "#F9D17C",
        rimShade: "#8D461E",
      },
      {
        id: "orange-peach",
        nameZh: "蜜桃橘",
        nameEn: "Peach",
        primary: "#FAAF89",
        eye: "#684638",
        rimShade: "#C77752",
      },
    ],
  },
  {
    id: "cow-cat",
    nameZh: "奶牛猫",
    nameEn: "Cow Cat",
    coat: "piebald",
    coatLabelZh: "黑白花色 · 围兜白袜",
    coatLabelEn: "Piebald Mask · White Bib & Socks",
    taglineZh: "切换主色仅染色斑区域，鼻梁白纹、胸口围兜与四只白袜恒定保留。",
    taglineEn:
      "Swatches tint only pigmented patches while keeping the white blaze, bib, and socks.",
    voiceDescZh: "活泼高音 · 1.17× 音高",
    voiceDescEn: "Brighter high tone · 1.17× pitch",
    vocalPitchFactor: 1.17,
    defaultPrimary: "#19191F",
    defaultEye: "#DCA033",
    defaultRimShade: "#777680",
    mouthInterior: "#973946",
    swatches: [
      {
        id: "cow-default",
        nameZh: "奶牛默认",
        nameEn: "Default",
        primary: "#19191F",
        eye: "#DCA033",
        rimShade: "#777680",
      },
      {
        id: "cow-ink",
        nameZh: "墨黑",
        nameEn: "Ink",
        primary: "#0F1217",
        eye: "#8CC792",
        rimShade: "#5D626D",
      },
      {
        id: "cow-slate",
        nameZh: "岩灰",
        nameEn: "Slate",
        primary: "#404653",
        eye: "#8ABFDE",
        rimShade: "#737B8C",
      },
      {
        id: "cow-cocoa",
        nameZh: "可可",
        nameEn: "Cocoa",
        primary: "#553B36",
        eye: "#DDB872",
        rimShade: "#886862",
      },
      {
        id: "cow-blueberry",
        nameZh: "蓝莓",
        nameEn: "Blueberry",
        primary: "#363455",
        eye: "#CBACE7",
        rimShade: "#6D6A91",
      },
    ],
  },
];

export interface ClipMeta {
  id: ClipId;
  nameZh: string;
  nameEn: string;
  frames: number;
  durationSec: number;
  loop: boolean;
  triggerZh: string;
  triggerEn: string;
}

export const CLIPS_CATALOG: ClipMeta[] = [
  { id: "idle", nameZh: "待机呼吸", nameEn: "Idle", frames: 32, durationSec: 4.0, loop: true, triggerZh: "抵达安全半径", triggerEn: "At rest radius" },
  { id: "walk", nameZh: "轻快漫步", nameEn: "Walk", frames: 16, durationSec: 0.72, loop: true, triggerZh: "近距离微移", triggerEn: "Gentle move" },
  { id: "run", nameZh: "飞奔追逐", nameEn: "Run", frames: 12, durationSec: 0.44, loop: true, triggerZh: "长距快移", triggerEn: "Fast chase" },
  { id: "sit", nameZh: "乖巧端坐", nameEn: "Sit", frames: 32, durationSec: 4.0, loop: true, triggerZh: "静置 45% 阈值", triggerEn: "45% idle timer" },
  { id: "loading", nameZh: "专注等待", nameEn: "Loading", frames: 32, durationSec: 3.2, loop: true, triggerZh: "等待三点气泡", triggerEn: "Wait indicator" },
  { id: "lie-down", nameZh: "趴下蜷缩", nameEn: "Lie down", frames: 16, durationSec: 2.1, loop: false, triggerZh: "静置 85% 阈值", triggerEn: "85% idle timer" },
  { id: "sleep", nameZh: "呼呼大睡", nameEn: "Sleep", frames: 16, durationSec: 3.6, loop: true, triggerZh: "熟睡漂浮 Zzz", triggerEn: "Deep sleep Zzz" },
  { id: "wake-up", nameZh: "伸懒腰醒", nameEn: "Wake up", frames: 42, durationSec: 2.8, loop: false, triggerZh: "睡中微移鼠标", triggerEn: "Gentle wake" },
  { id: "left-paw", nameZh: "左爪拍击", nameEn: "Left paw", frames: 16, durationSec: 0.42, loop: false, triggerZh: "全局左键点击", triggerEn: "Left click" },
  { id: "right-paw", nameZh: "右爪拍击", nameEn: "Right paw", frames: 16, durationSec: 0.42, loop: false, triggerZh: "全局右键点击", triggerEn: "Right click" },
  { id: "both-paws", nameZh: "双爪扑击", nameEn: "Both paws", frames: 20, durationSec: 0.52, loop: false, triggerZh: "全局中键点击", triggerEn: "Middle click" },
  { id: "spin-and-fall", nameZh: "转圈晕倒", nameEn: "Spin and fall", frames: 48, durationSec: 3.6, loop: false, triggerZh: "剧烈摇晃鼠标", triggerEn: "Shake hard" },
  { id: "purr-and-turn", nameZh: "呼噜转圈", nameEn: "Purr and turn", frames: 40, durationSec: 2.6, loop: false, triggerZh: "轻晃鼠标撸猫", triggerEn: "Shake gently" },
  { id: "stretch", nameZh: "弓背伸展", nameEn: "Stretch", frames: 24, durationSec: 2.8, loop: false, triggerZh: "闲置舒展筋骨", triggerEn: "Cat stretch" },
  { id: "meow", nameZh: "喵呜叫唤", nameEn: "Meow", frames: 28, durationSec: 1.1, loop: false, triggerZh: "快捷键 ⌘⇧M", triggerEn: "Hotkey ⌘⇧M" },
  { id: "roll", nameZh: "团身翻滚", nameEn: "Roll", frames: 24, durationSec: 0.64, loop: false, triggerZh: "滚轮 / 双指滚动", triggerEn: "Wheel scroll" },
];

export interface BenchmarkRow {
  dimensionZh: string;
  dimensionEn: string;
  v1ValueZh: string;
  v1ValueEn: string;
  v2ValueZh: string;
  v2ValueEn: string;
  deltaZh: string;
  deltaEn: string;
  status: "pass" | "note";
}

export const BENCHMARK_ROWS: BenchmarkRow[] = [
  {
    dimensionZh: "后台常驻内存占用",
    dimensionEn: "Background Memory",
    v1ValueZh: "355 MB+",
    v1ValueEn: "355 MB+",
    v2ValueZh: "19.6 MB",
    v2ValueEn: "19.6 MB",
    deltaZh: "-94.7%（零浏览器内核）",
    deltaEn: "-94.7% (zero WebView)",
    status: "pass",
  },
  {
    dimensionZh: "原生安装包体积",
    dimensionEn: "Native Installer Size",
    v1ValueZh: "11.2 MB",
    v1ValueEn: "11.2 MB",
    v2ValueZh: "4.75 MB / 822 KB",
    v2ValueEn: "4.75 MB / 822 KB",
    deltaZh: "macOS 通用包 / Windows x64",
    deltaEn: "macOS Universal / Windows x64",
    status: "pass",
  },
  {
    dimensionZh: "单帧矢量渲染耗时",
    dimensionEn: "Single-Frame Raster",
    v1ValueZh: "浏览器多进程合成",
    v1ValueEn: "Browser process compositing",
    v2ValueZh: "0.36 ms",
    v2ValueEn: "0.36 ms",
    deltaZh: "远低于 120 Hz 帧预算",
    deltaEn: "Well under 120 Hz frame budget",
    status: "pass",
  },
  {
    dimensionZh: "动画与物理内存分配",
    dimensionEn: "Animation Loop Allocs",
    v1ValueZh: "JS 垃圾回收波动",
    v1ValueEn: "JS GC pauses",
    v2ValueZh: "0 B / 帧",
    v2ValueEn: "0 B / frame",
    deltaZh: "连续追鼠丝滑不掉帧",
    deltaEn: "Zero GC stutter during chase",
    status: "pass",
  },
  {
    dimensionZh: "自适应省电帧率",
    dimensionEn: "Adaptive Power Pacing",
    v1ValueZh: "固定 60 Hz 常驻",
    v1ValueEn: "Fixed 60 Hz always-on",
    v2ValueZh: "最高 360 Hz → 0 Hz",
    v2ValueEn: "Up to 360 Hz → 0 Hz",
    deltaZh: "静坐 20 Hz · 熟睡 12 Hz · 暂停/锁屏 0 Hz",
    deltaEn: "Sit 20 Hz · Sleep 12 Hz · Paused 0 Hz",
    status: "pass",
  },
  {
    dimensionZh: "离线音效硬件释放",
    dimensionEn: "Audio Stream Release",
    v1ValueZh: "常驻音频句柄",
    v1ValueEn: "Persistent audio handle",
    v2ValueZh: "静音 3 秒自动休眠",
    v2ValueEn: "Auto-release after 3s silence",
    deltaZh: "不抢占蓝牙耳机与系统休眠",
    deltaEn: "Bluetooth & sleep friendly",
    status: "pass",
  },
];

export interface CrateModule {
  name: string;
  tag: string;
  roleZh: string;
  roleEn: string;
  detailZh: string;
  detailEn: string;
}

export const RUST_CRATES: CrateModule[] = [
  {
    name: "paw-core",
    tag: "0 Heap Allocs",
    roleZh: "2.5D 骨骼状态机与物理引擎",
    roleEn: "2.5D Rig FSM & Physics",
    detailZh:
      "全 f64 确定性 8 方向追踪、16 段程序化动画、线性 FOH 手势识别（轻晃/猛晃）与 3D 球形毛线球物理。",
    detailEn:
      "Deterministic f64 8-direction chase, 16 procedural clips, rate-independent shake detection, and 3D yarn ball physics.",
  },
  {
    name: "paw-render",
    tag: "96×96 SDF",
    roleZh: "局部 9 部件 SDF 与 tiny-skia 光栅",
    roleEn: "9-Part SDF & tiny-skia Raster",
    detailZh:
      "排除式深度遮挡、Marching Squares 白边轮廓提取、解析椭圆阴影与三层零裁切窗口布局。",
    detailEn:
      "Exclusion-based depth occlusion, Marching Squares die-cut border extraction, analytic shadow, and 3-layer zero-clip layout.",
  },
  {
    name: "paw-platform",
    tag: "Native OS",
    roleZh: "macOS AppKit & Win32 透明穿透窗",
    roleEn: "macOS & Win32 Click-Through",
    detailZh:
      "Nonactivating NSPanel（CGImage / IOSurface 三槽）与 Win32 Layered HWND（PerMonitorV2），支持最高 360 Hz 与锁屏感知。",
    detailEn:
      "Nonactivating NSPanel (CGImage / 3-slot IOSurface) and Win32 Layered HWND (PerMonitorV2), up to 360 Hz with lock sensing.",
  },
  {
    name: "paw-audio",
    tag: "Offline DSP",
    roleZh: "无锁实时离线合成音频引擎",
    roleEn: "Lock-Free Realtime Audio DSP",
    detailZh:
      "定制 cpal 0.18.2 + rtrb 无锁队列，实时合成 27 Hz 呼噜与多共振峰猫叫；静音 3 秒自动释放声卡，蓝牙切换安全。",
    detailEn:
      "Patched cpal 0.18.2 + rtrb ring buffer synthesizing 27 Hz purrs and multi-formant meows; drops stream after 3s silence.",
  },
  {
    name: "paw-app",
    tag: "Native UI",
    roleZh: "系统托盘、全局快捷键与原生设置窗",
    roleEn: "Tray, Hotkeys & Native Prefs",
    detailZh:
      "单实例锁、原生菜单栏/托盘多级滑块、AppKit / Win32 Common Controls v6 偏好设置窗与四档帧率调度器。",
    detailEn:
      "Single-instance flock, native menu/tray sliders, AppKit / Win32 Common Controls v6 preferences, and 4-tier frame pacing.",
  },
];

export const GITHUB_REPO_URL = "https://github.com/zijian567/TailKitty";
export const GITHUB_RELEASE_TAG = "v2.0.0";
export const GITHUB_RELEASES_URL = `${GITHUB_REPO_URL}/releases/tag/${GITHUB_RELEASE_TAG}`;
export const GITHUB_DOWNLOAD_BASE = `${GITHUB_REPO_URL}/releases/download/${GITHUB_RELEASE_TAG}`;

export const SHA256_CHECKSUMS = `eb6a3ddf8701843512b1e64a27b82e5869e2069bba1f5476a5c33f76f41461b4  TailKitty.app/Contents/MacOS/TailKitty
da4a5e94e03ffdc36b77c0fcd9cb9197e136d78c03d6963278e5d5a230e66c4a  TailKitty-macos-universal.zip
ea6a77abf2392e4379a4aba1febb4a86839e4484867008bd4fe64b0a9e1db677  TailKitty-macos-universal.dmg`;

export const WIN_SHA256_CHECKSUMS = `9901629706ee98636e6b656a4e0e6ec2d0d4affe1becf95bf197eba7eab3576a  TailKitty.exe
ce39c5e453d3665325d34c68430d0cb9b45b3ac26e85769b57e38dcb338120c1  TailKitty-windows-x64.zip`;

export const SHORTCUTS = [
  { keys: "⌘ / Ctrl + Shift + P", zh: "暂停 / 恢复（0 Hz 休眠）", en: "Pause / Resume (0 Hz sleep)" },
  { keys: "⌘ / Ctrl + Shift + M", zh: "触发角色喵叫与漫画气泡", en: "Trigger Meow & comic bubble" },
  { keys: "⌘ / Ctrl + Shift + O", zh: "打开原生偏好设置窗口", en: "Open native Preferences" },
];

export const DESKTOP_FILES: {
  id: DocFileId;
  filename: string;
  labelZh: string;
  labelEn: string;
}[] = [
  { id: "home", filename: "home.mdx", labelZh: "产品概览", labelEn: "Overview" },
  { id: "playground", filename: "playground.app", labelZh: "互动沙盒", labelEn: "Playground" },
  { id: "species", filename: "species.rs", labelZh: "三只猫", labelEn: "3 Cats" },
  { id: "audio", filename: "audio-dsp.rs", labelZh: "离线音效", labelEn: "Audio DSP" },
  { id: "benchmarks", filename: "benchmarks.json", labelZh: "架构实测", labelEn: "Benchmarks" },
  { id: "download", filename: "download.dmg", labelZh: "安装下载", labelEn: "Download" },
];
