<img src="assets/brand/logo.png" width="112" alt="TailKitty，一只抱着鼠标箭头的黑猫">

# TailKitty

基于 **纯 Rust + 96×96 角色局部 9 部件 SDF + `tiny-skia` CPU 光栅化 + 双端原生透明覆盖窗（macOS AppKit `NSPanel` / Windows Win32 Layered `HWND`）** 构建的跨平台原生桌面鼠标宠物应用（零 WebView、零 `wgpu`、零 `winit`/`tao`、零未公开私有系统 API）。

> **下载安装包（v2.0.0）**：[macOS Universal `.dmg`（4.75 MB）](https://github.com/zijian567/TailKitty/releases/download/v2.0.0/TailKitty-macos-universal.dmg) · [Windows x64 `.zip`（822 KB）](https://github.com/zijian567/TailKitty/releases/download/v2.0.0/TailKitty-windows-x64.zip) · [在线官网与互动沙盒](https://tailkitty.xmqinghe.com) · [查看全部 Release 资产与 SHA-256](https://github.com/zijian567/TailKitty/releases/tag/v2.0.0)

## 30 秒产品宣传片

[![TailKitty v2.0 30 秒实机宣传片（点击观看 1080p 有声完整版）](assets/screenshots/tailkitty-promo.gif)](https://tailkitty.xmqinghe.com/#scene-video)

> **1080p 有声高清版**（内嵌 `paw-audio` 离线实时合成三色音高猫叫、`27 Hz` 呼噜与原声配乐）：[前往官网剧场在线播放](https://tailkitty.xmqinghe.com/#scene-video) · [GitHub Release MP4 直链](https://github.com/zijian567/TailKitty/releases/download/v2.0.0/tailkitty-promo.mp4)

## 官网与互动沙盒预览

`website/` 目录内置基于 **Next.js 16 + Rust WebAssembly（直接复用 `paw-core` 与 `paw-render`）** 构建的互动展示官网与在线沙盒：

![TailKitty 互动展示官网首页](assets/screenshots/website-hero.png)

| 三只猫与 15 套独立色卡预设 | WebAssembly 实时互动沙盒（`/playground`） |
| --- | --- |
| ![三只猫与 15 套配色随心换](assets/screenshots/website-cats.png) | ![TailKitty 在线互动沙盒与毛线球物理](assets/screenshots/website-playground.png) |

![16 段程序化骨骼动画与 8 朝向逐帧检视器](assets/screenshots/website-spritesheet.png)

本地启动互动官网（默认运行在 `http://localhost:3000`）：

```bash
cd website
pnpm install
pnpm dev
```

## 在 Mac 上安装

1. 打开 `TailKitty-macos-universal.dmg`，将左侧的「TailKitty」拖到右侧的 `Applications` 文件夹。也可以选中应用并按 ⌘C，再按 ⇧⌘A 打开「应用程序」，按 ⌘V 粘贴。
2. 等待拷贝完成后推出磁盘映像，从「应用程序」打开 TailKitty。点击菜单栏的猫头图标即可打开偏好设置。

更新时先从菜单栏退出旧版。TailKitty 沿用原应用标识 `space.aimouse.pawcursor` 和设置目录，三只猫的设置会自动保留。

## 在 Windows 上安装

1. 下载并解压 `TailKitty-windows-x64.zip`，双击运行单文件 `TailKitty.exe`（Windows 10 / 11 x64，原生支持 Per-Monitor DPI v2 多屏缩放，无需安装任何额外运行时）。
2. 右键右下角系统托盘中的猫头图标即可切换黑猫 / 橘猫 / 奶牛猫、调节分级音量或打开偏好设置（`Ctrl + Shift + O`）。

## 切换角色

在菜单栏或系统托盘顶部选择「黑猫」「橘猫」或「奶牛猫」（Cow Cat），也可以在偏好设置的动画预览旁切换。桌面和预览同步更新。切回某只猫时恢复它上次的设置，重启后恢复上次选择的猫。

| 设置范围 | 保存内容 |
| --- | --- |
| 三只猫共享 | 总开关、总音量、操作音效分组及点击、滚轮、拖拽的开关与音量，跟随参数、休眠时间、语言 |
| 每只猫独立 | 毛色、眼圈颜色、体型、角色声音分组及猫叫、呼噜、转晕声的开关与音量 |

橘猫有虎斑、环纹尾巴和较低的叫声。奶牛猫默认是黑白花色，叫声比黑猫高。切换时沿用当前位置与运动进度，停止上一只猫的声音。恢复默认会重置共享设置及当前角色，保留其他角色的存档和当前语言。旧版设置沿用黑猫的配色、大小与声音，副毛色字段仅用于兼容。详见[黑猫逐帧对照与鼠标回放](./docs/BLACK_CAT_PARITY.md)。

## 音量与界面语言

在偏好设置（`⌘/Ctrl + Shift + O`）中，总开关、两组声音和六个单项都有各自的开关与音量滑块。每条滑块可以从 0% 到 100% 按 1% 调节。

在菜单栏或系统托盘中，展开带百分比的「操作音效」或当前角色的声音菜单。上方是分组音量快捷档位，下方可以单独开关和调整三种声音。总音量快捷档位保留在「总音量」中。

- macOS 菜单使用复选框和滑块。拖动时会试听该项，打开的偏好设置同步显示百分比。在偏好设置里修改同一项，菜单也会更新。
- Windows 托盘展开单项后可以切换开关，按 1% 微调，或直接选取 0%、25%、50%、75%、100%。

| 分组 | 可独立调节的声音 |
| --- | --- |
| 操作音效 | 点击、滚轮、拖拽（抓起和松手） |
| 黑猫声音 / 橘猫声音 / 奶牛猫声音 | 猫叫、呼噜、转晕 |

实际音量等于总音量 × 分组音量 × 单项音量。总音量 40%、操作音效 50%、点击 60% 时，点击的实际音量为 12%。关闭上级开关会保留下级设置。把一项调到 0% 不会改变它的勾选状态，角色动作和气泡也不受影响。

点「试听」或拖动单项滑块，可以在任意开关关闭时听到该项声音。试听不会改动开关，暂停或任一层音量为 0% 时保持安静。分组和总音量滑块优先沿用最近试听的样音，点击另一项会立即替换上一段试听。

界面语言可在设置或托盘的「中文 / English」中选择。重启后恢复语言、九个开关和九个音量值。旧配置沿用原有设置，新增单项默认开启且音量为 100%。

## 角色数据

- [角色目录](./pawcursor-rs/crates/paw-core/src/species.rs)中的 `SPECIES` 决定菜单与选择器顺序。存档使用固定的 `id`，角色资料提供名称、骨骼比例、毛纹类型、配色与音高。
- [设置模型](./pawcursor-rs/crates/paw-core/src/types.rs)将当前角色保存在原有顶层字段中，其他角色的非默认设置存入以角色 ID 为键的 `speciesSettings`。切换时只交换角色独立字段。未识别的旧 ID 回退到黑猫。
- 新增同骨骼角色时，登记角色资料并检查配色和声音分组名称。若需要新的花纹，在 `CoatPattern` 中添加类型，并在渲染器及色卡中处理。旧角色继续使用同一套动作和声音事件。

## 架构概览

- **`pawcursor-rs/crates/paw-core`**：全 `f64` 确定性 2.5D 骨骼状态机、角色目录、三只猫共用的 16 段程序化动画与 8 个朝向、线性 FOH 速率无关手势识别、滚轮翻滚与 3D 球形毛线球物理（热路径 0 堆分配）。
- **`pawcursor-rs/crates/paw-render`**：96×96 局部多部件 SDF 遮挡合成器、轮廓/边缘高光带提取、封闭解析椭圆联合阴影、`tiny-skia` 贴纸矢量光栅化与三层零裁切窗口协调布局。
- **`pawcursor-rs/crates/paw-platform`**：macOS（`CGImage` 默认 / `IOSurface` 三槽可选）与 Windows（`UpdateLayeredWindow` / `ULWIndirect` + Per-Monitor DPI v2 Manifest）独立原生穿透透明覆盖窗、会话锁屏/熄屏状态感知与刷新率探测（支持最高 360 Hz）。
- **`pawcursor-rs/crates/paw-audio`**：基于定制修补的 `vendor/cpal-0.18.2` + `rtrb` 无锁实时合成离线音频引擎（27 Hz 呼噜与多共振峰叫声，懒打开、静音 3 秒自动释放、设备热切换安全）。
- **`pawcursor-rs/crates/paw-app`**：单实例锁、原生系统托盘（macOS `tray-icon` / Win32 原生 `Shell_NotifyIconW`）、全局快捷键、U2 原生设置窗（AppKit / Win32 Common Controls v6）与分级帧率调度器（活跃 / 静坐 20 Hz / 深睡 12 Hz / 暂停锁屏 0 Hz）。

## 目录结构

- `pawcursor-rs/`：Pure Rust Workspace 与 vendored `cpal-0.18.2`、黄金对照测试夹具（`tests/golden/`）
- `website/`：Next.js 16 互动展示官网与在线沙盒（复用 `paw-core` + `paw-render` 编译为 WebAssembly 实时渲染，见 [docs/WEBSITE_DESIGN.md](./docs/WEBSITE_DESIGN.md)）
- [品牌素材](assets/brand/README.md)包含透明 Logo、暖黄色应用图标、Windows 多尺寸图标和 macOS 菜单栏模板。
- `scripts/`：macOS Universal（`arm64 + x86_64`）原生打包脚本与图标生成脚本
- `.github/workflows/ci-release.yml`：macOS + Windows 双端构建、验证、签名公证 CI 工作流
- `docs/`：冻结规范 [PURE_RUST_ARCHITECTURE_RFC.md](./docs/PURE_RUST_ARCHITECTURE_RFC.md) 及 M0–M5 全阶段验收报告与实测数据

## 本地构建、测试与打包

确保本机已安装 Rust 工具链（`~/.cargo/bin`）：

```bash
cd pawcursor-rs

# 1. 零警告编译检查（macOS 本机 / x86_64 / Windows 交叉检查）
RUSTFLAGS="-Dwarnings" cargo check --workspace --all-targets

# 2. 运行全量单元、黄金对拍、分配预算与音频测试
cargo test -p paw-core -p paw-audio -p paw-platform -p paw-app
cargo test -p paw-render --lib
cargo test --release -p paw-render --test sdf_golden_parity --test cat_layout --test cat_effects
cargo test --release -p paw-render --test alloc_budget -- --nocapture
cargo test --manifest-path vendor/cpal-0.18.2/Cargo.toml --lib -- --skip test_record --skip test_play
cargo test --manifest-path vendor/cpal-0.18.2/Cargo.toml --doc

# 3. 直接启动桌面宠物（macOS）
cargo run --release -p paw-app
```

macOS 可选跟随测试在 `pawcursor-rs/` 目录运行。用 `--follow-bench-secs` 指定时长，搭配 `--follow-bench-species` 选择角色。省略角色参数时默认测试黑猫。以下命令测试奶牛猫 10 秒。

```bash
cargo run --release -p paw-app -- --follow-bench-secs=10 --follow-bench-species=cow-cat
```

从仓库根目录构建 macOS 通用应用（`arm64 + x86_64`）。只构建应用时使用 `--app-only`。完整打包需要 Xcode 命令行工具、Python 3.11 或更新版本及 pip。脚本在临时目录安装 [固定版本的 DMG 构建工具](scripts/dmg/requirements.txt)，首次打包需要联网或提供本地 wheel。运行应用不需要 Python。

```bash
./scripts/package-macos-universal.sh
(cd dist && shasum -a 256 -c TailKitty-macos-universal.sha256)
```

完整打包后，`dist/` 下会生成 `TailKitty.app` 和以 `TailKitty-macos-universal` 命名的 DMG、ZIP 与 SHA-256 校验文件。默认本地构建使用临时签名，正式发布流程会签名并公证应用和 DMG。

已有签名的 `dist/TailKitty.app` 时，运行 `./scripts/package-macos-dmg.sh` 可以单独重建 DMG。该脚本生成普通和 Retina 两套背景，挂载成品并验证应用签名、文件内容、图标位置及 `/Applications` 链接。单独打包后如需分发，应随新镜像更新校验文件。

Windows 发布包为 `TailKitty-windows-x64.zip`，内含 `TailKitty.exe`。

### macOS 三只猫跟随测试

从仓库根目录运行以下命令。脚本会创建新的输出目录，依次对黑猫、橘猫和奶牛猫各测试 60 秒。三轮均使用打包后的实际程序、椭圆形模拟鼠标轨迹和原生透明窗口。默认体型下，跟随期间普通移动按帧中和帧首采样，按键、滚轮与拖拽保留系统事件。坐下、睡眠和暂停仍使用各自的低功耗档位。

```bash
python3 scripts/bench-macos-follow.py "/tmp/paw-follow-$(date +%Y%m%d-%H%M%S)"
```

在刷新率至少为 60 Hz 的屏幕上，通过条件包括每只猫连续 60 秒、每个整秒提交 60 帧、全部为奔跑帧、无跳过和调度超时，相邻提交的最长间隔低于上轮的 25.64 毫秒。脚本保留原始提交时间和慢帧分段耗时，任一角色未通过都会以非零状态退出。报告统计应用完成窗口提交的时刻，屏幕实际显示时间和物理鼠标输入延迟需要另行测量。

#### 核对系统合成显示时间

macOS 14.2 及以上可用。需要 Python 3 和 Xcode 命令行工具。先运行上一节的构建命令。两种模式都需要终端已有屏幕录制权限，外接鼠标模式还需要输入监控权限。脚本会先检查权限，缺少权限时退出。每个角色独立测量 60 秒，可用 `--species black-cat`、`orange-cat` 或 `cow-cat` 单测一只。

用相同的自动椭圆轨迹分别测量两轮，比较模拟输入到窗口显示的延迟。每轮按黑猫、橘猫、奶牛猫顺序运行。可与关闭观察器的常规测试对照。

```bash
out="/tmp/paw-display-$(date +%Y%m%d-%H%M%S)"
for round in 1 2; do
  python3 -B scripts/macos-follow/measure.py "$out/round-$round"
done
```

用一只外接 USB 或蓝牙鼠标实测时，按终端提示在主屏中央持续画大椭圆，不点击、不使用触控板。保持同一块屏幕、默认体型和至少 60 Hz 的刷新率。三只猫自动依次切换，约需 3 分 10 秒。

```bash
python3 -B scripts/macos-follow/measure.py --mouse "/tmp/paw-mouse-$(date +%Y%m%d-%H%M%S)"
```

- 常规跟随把 AppKit 事件处理安排在帧间，帧首仍读取新坐标。即使上一帧耗时较长，剩余时间也可以用来处理队列。进入跟随或切换屏幕时，若当前显示器提供有效的高刷新率时间戳且刷新率是 60 Hz 的整倍数，按最近的显示刷新边界提前约 5 毫秒安排唤醒。随后按原有绝对时间表运行。旧系统或刷新时间不可用时沿用固定时钟。
- 小尺寸角色在 576 × 576 逻辑点的透明窗口里移动，给快速转向和连续追踪留出空间。CGImage 提交前只裁去完全透明的外圈，按物理像素偏移还原位置，渲染缓冲区、世界坐标、点击穿透和特效分层保持原样。
- 测量程序只观察测试进程的猫身窗口。按帧尺寸、透明度掩码面积和位置矩匹配应用提交与 ScreenCaptureKit 的 `displayTime`，排除重复或歧义帧。原始图像不落盘。报告保留时间戳、窗口几何、数值摘要和未匹配帧编号。
- 自动模式从模拟输入计时。外接鼠标模式走桌面真实输入路径，使用 IOHID 的非零位移报告时间，按每帧使用的首末采样向前关联最多 8 毫秒，报告以末次关联为起点。这是时间关联估计。无真实移动时测试失败，不补模拟输入。两种模式的终点都是 WindowServer 的窗口显示时间。物理移动到屏幕亮起仍需要外部光学测量。
- `summary.json` 汇总提交帧率、超时、匹配率及延迟，角色目录内的 `analysis.json` 记录逐帧对应关系。`consecutive_display_gaps_ms` 仅统计连续提交且两帧均唯一匹配的显示间隔。`display_gaps_ms` 保留全部匹配间距，可能跨过缺失样本。显示观察会增加系统负载。连续帧的最长显示间隔达到 31.80 毫秒、匹配率低于 95%、无有效测量、任一秒的提交数不足或超时均会让脚本以非零状态退出。实鼠模式允许转身，每秒需有可验证的移动和显示样本。

### 默认全局快捷键
- `⌘/Ctrl + Shift + P`：暂停 / 恢复桌面宠物（暂停进入 0 Hz 零提交休眠）
- `⌘/Ctrl + Shift + M`：触发叫声与漫画气泡
- `⌘/Ctrl + Shift + O`：打开原生偏好设置窗
