# TailKitty 技术架构设计文档（Rust + Tauri v2）

> 历史方案。当前版本使用纯 Rust 原生窗口，支持黑猫、橘猫和奶牛猫，按角色保存配色、体型与角色声音设置。构建方式与模块说明见[仓库首页](../README.md)。

## 1. 总体架构概览

项目采用 **Rust + Tauri v2 + TypeScript + HTML5 Canvas 2D** 跨平台原生桌面架构：
- **Rust 原生内核（`src-tauri/`）**：负责操作系统级高频全局鼠标位置采样、全局左/右/中键与滚轮事件钩子、多显示器透明鼠标穿透置顶窗口（`Overlay`）动态调度、系统菜单栏/托盘（`TrayIcon`）、全局快捷键以及原子化本地 JSON 配置持久化。安装包仅 `~10MB`，常驻内存远低于 Electron。
- **轻量系统原生 WebView 渲染层（`src/`）**：
  1. **桌面全局透明跟随窗口**（`?window=overlay`，纯 Canvas Dirty-Rect 局部渲染，零 React 重绘开销）；
  2. **客户端控制中心窗口**（`?window=main`，包含外观手感设置面板、内置动作试验沙盒 Playground、以及 16 动作 × 8 方向骨骼帧表检视器，基于 Radix UI / shadcn 无障碍组件构建）。

```mermaid
flowchart TB
  subgraph OS["操作系统原生层 (macOS / Windows / Linux X11)"]
    Cursor["全局物理指针坐标 & 多显示器拓扑"]
    MouseButtons["全局鼠标按键状态 & 滚轮事件监听<br/>(CoreGraphics / AppKit / Win32 / X11)"]
  end

  subgraph RustCore["Rust 原生后端 (src-tauri/src/*)"]
    Tracker["60Hz 指针与按键采样线程<br/>(DPI 物理→逻辑坐标精确换算 & 跨屏跟随)"]
    Store["配置状态管理与持久化<br/>(AppConfigDir/paw-settings.json)"]
    Tray["系统菜单栏 / 托盘 & 全局快捷键<br/>(tauri::tray + plugin-global-shortcut)"]
    Events["Tauri Event / Command 总线"]
  end

  subgraph Overlay["桌面透明穿透窗口 (?window=overlay)"]
    OverlayLoop["Dirty-Rect 高帧率 Canvas 渲染循环<br/>(set_ignore_cursor_events = true)"]
  end

  subgraph MainWin["客户端控制中心窗口 (?window=main)"]
    SettingsUI["宠物外观与手感设置面板"]
    PlaygroundUI["内置动作沙盒 (Playground)"]
    SheetUI["16 动作×8 方向骨骼帧检视器"]
  end

  subgraph Engine["共享 2.5D 骨骼贴纸引擎 (src/engine/*)"]
    Controller["PetController<br/>弹簧追踪 / 摇晃识别 / 行为状态机"]
    Rig["Rig3D & Clips<br/>局部 3D 骨骼链 + 16 段程序化动画"]
    Sticker["StickerRenderer<br/>2.5D 投影深度排序 + 统一白边模切贴纸"]
    Audio["PetSoundEngine<br/>WebAudio 离线程序化音效合成"]
    AIHook["AIAdapter<br/>预留 AI 外观/性格与气泡助手契约"]
  end

  Cursor --> Tracker
  MouseButtons --> Tracker
  Tracker --> Events
  Tray <--> Store
  Store <--> Events
  Events -->|"paw://cursor-event & paw://settings"| OverlayLoop
  Events <-->|"invoke commands & live sync"| MainWin
  OverlayLoop --> Controller
  MainWin --> Engine
  Controller --> Rig --> Sticker
  Controller --> Audio
```

---

## 2. Rust 原生桌面层关键设计

### 2.1 透明鼠标穿透覆盖层（Overlay Window）
- **Tauri v2 原生属性**：
  - 启用 `macOSPrivateApi: true` 以支持 macOS `WKWebView` 真正全透明背景。
  - 窗口配置：`transparent(true)`、`decorations(false)`、`always_on_top(true)`、`skip_taskbar(true)`、`resizable(false)`、`shadow(false)`、`focused(false)`。
  - 启动时在 Rust 侧调用：
    - `overlay.set_ignore_cursor_events(true)`：由 OS 窗口服务器直接将所有鼠标点击、拖拽、悬停事件 100% 透传给底层软件。
    - `overlay.set_visible_on_all_workspaces(true)`：跨所有虚拟桌面空间常驻跟随。
- **Retina / 多显示器 DPI 精准对齐**：
  - Rust 侧统一使用 `app.cursor_position()`（物理像素 `PhysicalPosition<f64>`）与 `app.available_monitors()`（物理边界 `PhysicalPosition` / `PhysicalSize` + `scale_factor`）命中当前显示器。
  - 当鼠标跨入另一台显示器时，自动将 `overlay` 窗口无缝贴合到目标显示器物理边界，并按公式换算为 WebView 内部精确逻辑坐标：
    $$x_{\text{logical}} = \frac{x_{\text{cursor}} - x_{\text{monitor}}}{\text{scale\_factor}}, \quad y_{\text{logical}} = \frac{y_{\text{cursor}} - y_{\text{monitor}}}{\text{scale\_factor}}$$
  - 彻底杜绝 macOS Retina `2x` 与 Windows `125%/150%` 缩放下的坐标偏移问题。

### 2.2 免侵入权限的 Rust 全局鼠标事件采集
- **坐标移动与摇晃识别（全平台零权限）**：Rust 采样线程以 `~16ms (60Hz)` 读取 `app.cursor_position()`，仅在位置变化或按键触发时向 `overlay` 窗口发射轻量事件，空闲静止时不产生无效 IPC 洪泛。
- **全局左/右/中键点击与滚轮事件**：
  - **macOS 原生 FFI（`src-tauri/src/input_macos.rs`）**：直接链接系统 `CoreGraphics` 框架调用 `CGEventSourceButtonState(kCGEventSourceStateCombinedSessionState, button)` 检测全局左键（`0`）、右键（`1`）、中键（`2`）按下/抬起边缘，并通过 AppKit `NSEvent::addGlobalMonitorForEventsMatchingMask(NSEventMaskScrollWheel)` 捕获全局滚轮事件——**全程无需申请键盘监控类的侵入式辅助功能权限**。
  - **Windows / Linux（`device_query` / 原生 API）**：Windows 下通过 Win32 `GetAsyncKeyState`，Linux X11 下通过 `XQueryPointer` 采集全局按键状态。
- **后台常驻生命期**：关闭控制中心主窗口时拦截 `CloseRequested` 并执行 `window.hide()`，保持菜单栏托盘与桌面鼠标宠物持续后台运行；仅在托盘菜单点击「退出 TailKitty」时彻底退出进程。

---

## 3. 原创 3D IK + 2D SDF 曲面融合 + 贝塞尔贴纸渲染管线

正式版应用不暴露任何调试骨骼线，而是采用与原版同源的 **3D 双骨 IK → 2D 有向距离场（SDF）Metaball 平滑融合 → Marching Squares 亚像素等值线提取 → Taubin 保体积平滑与闭合二次贝塞尔贴纸描边** 管线：

1. **局部三维双骨 IK 与 10 节柔性尾链（`src/engine/rig3d.ts`, `clips.ts`）**：
   - 以 `22°` 俯仰角正交投影局部 3D 关节空间，四肢均通过余弦定理解算精确双骨 IK，杜绝动作混合与拍爪时的肢体拉伸变形；尾巴由 10 节柔性链组成，受转向角速度驱动产生离心摆尾惯性。
2. **2D SDF Metaball 平滑融合与闭合二次贝塞尔轮廓（`src/engine/sdfBezier.ts`）**：
   - 躯干、头颊、双耳、四肢与尾巴以解析胶囊体/椭圆/圆角三角形写入局部 2D 距离场网格，经多项式 `smin` 平滑融合与可分离滤波消除一切几何圆拼接接缝。
   - 通过 Marching Squares 提取 `d = 0` 亚像素轮廓环，经 Taubin 平滑后生成 $C^1$ 连续闭合二次贝塞尔路径，在 Retina 画布上直接矢量描出纯净白边模切贴纸与柔和底影，无限放大不失真。
3. **包裹式分层毛纹与低位大瞳五官（`src/engine/stickerRenderer.ts`）**：
   - 在闭合贝塞尔轮廓裁切区内按深度顺序叠加前景肢体暖色高光分割线、包裹式虎斑/面罩/里白毛纹，以及低位大圆瞳孔与暖金虹膜环。
4. **C2 五次样条动作混合与精准拍爪物理（`src/engine/controller.ts`）**：
   - 所有状态切换采用五次 Hermite 曲线 $s(u)=10u^3-15u^4+6u^5$ 交叉混合，结合 16 相位步态匹配彻底消除切帧跳变与滑步；
   - 航向角采用临界阻尼 PD 弹簧（`360°` 连续无级转向）+ 速度前瞻；点击时将屏幕点击像素逆投影回 3D 地面，驱动前爪 IK 精准拍在被点击的那一个像素点上（冲刺途中点击自动入队落地即拍）。

---

## 4. 工程目录结构

```text
ai-monse/
├── docs/
│   ├── PRD.md                             # 产品需求文档
│   ├── ARCHITECTURE.md                    # Rust + Tauri v2 技术架构设计
│   └── ANIMATION_AND_INTERACTION_SPEC.md  # 状态机、16 段动画与客户端界面规范
├── .interface-design/
│   └── system.md                          # 客户端贴纸桌面视觉 Token 与组件规范
├── src-tauri/                             # Rust 原生后端
│   ├── Cargo.toml                         # Rust 依赖与 macos-private-api / tray-icon 特性
│   ├── tauri.conf.json                    # Tauri v2 应用、窗口与打包配置
│   ├── capabilities/default.json          # Tauri v2 权限声明
│   ├── icons/                             # 应用与菜单栏托盘图标资源
│   └── src/
│       ├── main.rs                        # Rust 进程入口
│       ├── lib.rs                         # 双窗口初始化、托盘菜单、全局快捷键与 IPC 命令
│       ├── settings.rs                    # PetSettings Rust 结构体与 JSON 持久化
│       └── tracker.rs                     # 60Hz 跨屏指针追踪与跨平台全局鼠标按键/滚轮采集
└── src/                                   # WebView 前端与 2.5D 骨骼引擎
    ├── engine/                            # 纯 TypeScript 核心骨骼与物理引擎
    │   ├── types.ts                       # 8 方向、16 动作、7 动物与配置类型
    │   ├── species.ts                     # 7 款原创动物解剖比例与配色预设
    │   ├── rig3d.ts                       # 局部 3D 骨骼结构与 2.5D 投影计算
    │   ├── clips.ts                       # 16 段程序化骨骼动画关键帧求值器
    │   ├── stickerRenderer.ts             # 离屏模切白边贴纸合成、气泡特效与骨骼调试绘制
    │   ├── controller.ts                  # 弹簧追踪物理、摇晃手势识别与行为状态机
    │   ├── soundEngine.ts                 # WebAudio 离线程序化萌宠音效合成
    │   └── aiAdapter.ts                   # 预留 AI 外观生成与桌面气泡助手扩展接口
    ├── lib/
    │   └── desktopBridge.ts               # Tauri v2 IPC / Event 桥接（兼容浏览器独立调试降级）
    ├── components/
    │   ├── ui/                            # Radix UI / shadcn 标准基础组件
    │   └── pet/                           # PetClipCanvas 实时贴纸画布组件
    └── views/
        ├── DesktopOverlayView.tsx         # 桌面透明穿透层纯 Canvas 视图 (?window=overlay)
        ├── ControlCenterApp.tsx           # 客户端主控窗口壳层 (?window=main)
        ├── SettingsPanel.tsx              # 外观、手感、音效与快捷键设置面板
        ├── PlaygroundPanel.tsx            # 内置交互试验沙盒（毛线球、模拟右键文件、11 动作底座）
        └── RigSheetPanel.tsx              # 16 动作 × 8 方向骨骼与序列帧检视器
```
