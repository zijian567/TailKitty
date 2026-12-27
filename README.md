# PawCursor v2（喵鼠）

基于 **纯 Rust + 96×96 角色局部 9 部件 SDF + `tiny-skia` CPU 光栅化 + 双端原生透明覆盖窗（macOS AppKit `NSPanel` / Windows Win32 Layered `HWND`）** 构建的跨平台原生桌面鼠标宠物应用（零 WebView、零 `wgpu`、零 `winit`/`tao`、零未公开私有系统 API）。

## 架构概览

- **`pawcursor-rs/crates/paw-core`**：全 `f64` 确定性 2.5D 骨骼状态机、16 段程序化动画、7 款原创贴纸角色、线性 FOH 速率无关手势识别、滚轮翻滚与 3D 球形毛线球物理（热路径 0 堆分配）。
- **`pawcursor-rs/crates/paw-render`**：96×96 局部多部件 SDF 遮挡合成器、轮廓/边缘高光带提取、封闭解析椭圆联合阴影、`tiny-skia` 贴纸矢量光栅化与三层零裁切窗口协调布局。
- **`pawcursor-rs/crates/paw-platform`**：macOS（`CGImage` 默认 / `IOSurface` 三槽可选）与 Windows（`UpdateLayeredWindow` / `ULWIndirect` + Per-Monitor DPI v2 Manifest）独立原生穿透透明覆盖窗、会话锁屏/熄屏状态感知与刷新率探测（支持最高 360 Hz）。
- **`pawcursor-rs/crates/paw-audio`**：基于定制修补的 `vendor/cpal-0.18.2` + `rtrb` 无锁实时合成离线音频引擎（27 Hz 呼噜与多共振峰叫声，懒打开、静音 3 秒自动释放、设备热切换安全）。
- **`pawcursor-rs/crates/paw-app`**：单实例锁、原生系统托盘（macOS `tray-icon` / Win32 原生 `Shell_NotifyIconW`）、全局快捷键、U2 原生设置窗（AppKit / Win32 Common Controls v6）与分级帧率调度器（活跃 / 静坐 20 Hz / 深睡 12 Hz / 暂停锁屏 0 Hz）。

## 目录结构

- `pawcursor-rs/`：Pure Rust Workspace 与 vendored `cpal-0.18.2`、黄金对照测试夹具（`tests/golden/`）
- `assets/icons/`：应用与系统托盘图标（`icon.png`、`icon.ico`、`tray.png` 等）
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
cargo test --release -p paw-render --test sdf_golden_parity
cargo test --release -p paw-render --test alloc_budget -- --nocapture
cargo test --manifest-path vendor/cpal-0.18.2/Cargo.toml --lib -- --skip test_record --skip test_play
cargo test --manifest-path vendor/cpal-0.18.2/Cargo.toml --doc

# 3. 直接启动桌面宠物（macOS）
cargo run --release -p paw-app
```

打包 macOS Universal `.app`（`arm64 + x86_64`）：

```bash
./scripts/package-macos-universal.sh
```

### 默认全局快捷键
- `⌘/Ctrl + Shift + P`：暂停 / 恢复桌面宠物（暂停进入 0 Hz 零提交休眠）
- `⌘/Ctrl + Shift + M`：触发叫声与漫画气泡
- `⌘/Ctrl + Shift + O`：打开原生偏好设置窗
