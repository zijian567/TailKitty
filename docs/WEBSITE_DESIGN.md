# TailKitty 官网设计文档（Next.js + Cat Cursor 风格范式 + 真实 Rust WASM）

> **文档状态**：v2.0（参照 [catcursor.space](https://www.catcursor.space/) & `play.catcursor.space` 视觉与交互体系重塑）  
> **目标产品**：**TailKitty**（项目代号 `ai-monse`，v2.0.0 — 纯 Rust 跨平台原生桌面鼠标宠物）  
> **底层架构**：Next.js 16（App Router + React 19 + TypeScript）+ Tailwind CSS v4 + Radix UI 原语 + **真实 Rust 核心 WebAssembly（`website/paw-wasm/` -> `public/wasm/paw_wasm.wasm`，直接复用 `paw-core` + `paw-render` `tiny-skia` 96×96 SDF + `paw-audio/src/dsp.rs`）**

---

## 1. 视觉风格与参考对标（`catcursor.space`）

整站严格采用 [catcursor.space](https://www.catcursor.space/) 极简、温润、高呼吸感的贴纸产品官网设计语言，同时 100% 忠实于 TailKitty 的开源免费定位、三只猫（黑猫 / 橘猫 / 奶牛猫）、15 套色卡与纯 Rust 实测工程数据：

### 1.1 色彩令牌

| 角色 | CSS Variable | HEX | 用途 |
| :--- | :--- | :--- | :--- |
| 页面画布 | `--ground` | `#eaeaea` | 全站温润中性浅灰底色 |
| 卡片与白纸面 | `--paper` | `#f6f6f3` | 首屏下载卡片、导航胶囊、展示框外沿（`6px solid #f6f6f3`）、贴纸猫白边 |
| 悬停与分割线 | `--dim` / `--line` | `#dcdcd9` / `#d4d4d1` | 胶囊悬停、板块间 `2px solid #d4d4d1` 分割线 |
| 主文字与墨黑主钮 | `--ink` | `#050505` | 标题、下载主按钮（macOS / Windows）、光标点与黑猫剪影 |
| 正文说明文字 | `--text` | `#4c4c4a` | 副标题、场景说明、FAQ 正文与页脚 |
| 招牌暖琥珀 | `--amber` | `#e9b53a` | 首屏大猫脚下倾斜椭圆垫、倾斜胶带、`"New"` 角标、主互动按钮与激活光环 |
| 毛线球暖陶红 | `--yarn` | `#d8573d` | 滚动追逐毛线球与逗猫棒羽饰点缀 |

### 1.2 排印、圆角与克制装饰
- **字体**：`Figtree`（`500` / `700`）+ `Noto Sans SC` + `IBM Plex Mono`（用于版本号、快捷键、校验值与帧率数据，开启 `tabular-nums`）。
- **尺度**：首屏 `<h1>` `clamp(40px, 5.2vw, 62px)`、`line-height: 1.04`、`-0.03em` 紧字距；主价格/开源标尺 `64px / -0.04em`；导览标题 `clamp(28px, 3vw, 44px)`；FAQ 标题 `22px`、正文 `17px`。
- **圆角**：主卡片、导览相框与功能大卡片统一 `28px` 大圆角；导航与按钮统一全胶囊圆角（高度 `44px` / `56px`）；角标（`New`）`10px` 轻旋 `8deg`。
- **品牌触感微细节**：
  - 首屏卡片右上角斜贴 `24deg` 撕边胶带（`TailKitty 2.0 · 纯 Rust`）与随风轻晃的贴纸风金铃羽饰逗猫棒（尊重 `prefers-reduced-motion`）；
  - 首屏右侧无边框直接坐落于 `#e9b53a` 倾斜琥珀椭圆垫上的大号实时 WASM 贴纸猫（点击可切动作并播放真实 `dsp.rs` 音效）；
  - 首屏底缘居中橙猫与 `"向下滚动 ↓"` 气泡导引，随滚动陪伴进入 4 幕核心展示。

---

## 2. 站点路由与页面结构

| 路由 | 对标参考 | 核心职责与互动内容 |
| :--- | :--- | :--- |
| **`/`** | `catcursor.space` | **产品主官网**：顶栏胶囊导航 + 左右双栏 Hero（左侧大标题与 `28px` 下载卡片，右侧大号实时 WASM 猫与琥珀椭圆垫）+ 底部橙猫滚动导引 + **4 幕交替产品导览**（真实 6 格动作演示 / 三只猫 15 套实时色卡切换 / 三级音量与真实 Rust DSP 试听 / 纯 Rust M5 实测性能对照）+ **3 列 6 问 FAQ** + 极简页脚 + 安装与 SHA-256 校验弹窗 |
| **`/playground`** | `play.catcursor.space` | **全屏沉浸式互动沙盒**：顶栏角色切换圆环（黑猫 / 橘猫 / 奶牛猫）+ 色卡点 + 音效开关 + `Sprite sheet` 切换；开阔 `#eaeaea` 桌面上运行真实 `PetController` + `YarnBallPhysics` 3D 球形毛线球 + `16px` 白边黑圆点准星 + 可拖拽 `meow.txt` 模拟 macOS 文件（支持毛玻璃 Finder 右键菜单与带红黄绿灯的 TextEdit 窗）；底部 **11 格实时动画船坞**（倾斜椭圆垫，激活变 `#e9b53a`）与左侧滑出式 **竖向琥珀音量条** |
| **`/playground#sheet`** | `play.catcursor.space/#sheet` | **骨骼与 16 段帧表检视器**：左侧高清大画布与 8 方向圆环、右侧 16 段动画胶囊 + 逐帧步进/进度滑块 + 3×3 方位盘 + `0.25×/0.5×/1×` 倍速 + 真实彩虹 3D 骨骼 `Show bones` 开关；下方列出全部 16 段动画的横向帧条带与帧数/时长元信息 |

---

## 3. Next.js + 真实 Rust WASM 架构

```text
website/
├── paw-wasm/                         # 独立 Cargo cdylib，零修改 pawcursor-rs/
│   └── src/lib.rs                    # 链接 paw-core + paw-render + paw-audio/src/dsp.rs
├── public/
│   ├── brand/                        # icon.png, logo.png, tray.png
│   └── wasm/paw_wasm.wasm            # 833 KB 真实 Rust 引擎发布产物
└── src/
    ├── app/
    │   ├── layout.tsx                # Figtree + Noto Sans SC + IBM Plex Mono + LocaleProvider
    │   ├── globals.css               # catcursor.space 令牌、胶囊按钮、逗猫棒动效、Finder 毛玻璃
    │   ├── page.tsx                  # 主官网入口
    │   └── playground/page.tsx       # 沉浸式沙盒（#view-play）与骨骼帧表（#sheet）
    ├── components/
    │   ├── landing-page.tsx          # 首页（Header + Hero + 4 幕实时导览 + FAQ + 安装弹窗 + Footer）
    │   ├── playground-app.tsx        # /playground 全屏沙盒 + 11 格船坞 + meow.txt + #sheet 检视器
    │   ├── site-brand-mark.tsx       # 白边猫头品牌 Logo SVG + 倾斜胶带逗猫棒装饰组件
    │   ├── cat-canvas.tsx            # 复用真实 WASM 2.5D SDF 猫画布（支持固定相位截帧与实时播放）
    │   ├── locale-provider.tsx       # 跨路由中/英双语状态
    │   └── ui/                       # Radix UI 原语（Slider、Switch、Dialog 等）
    └── lib/
        ├── paw-wasm.ts               # WebAssembly 流式加载与像素反预乘直出
        ├── audio-synth.ts            # 真实 dsp.rs PCM 播放 + 三级乘法音量计算
        └── tailkitty-data.ts         # 三只猫、15 色卡、16 动作、M5 实测与双语字典单一事实源
```

---

## 4. 可访问性与现代 Web 规范

- 严格单一 `<main>`、唯一 `<h1>`、语义化 `<header>` / `<nav>` / `<footer>` / `<dialog>` 与无障碍 Skip Link。
- 所有动画装饰（逗猫棒晃动、桌面跟随、沙盒循环）均遵守 `@media (prefers-reduced-motion: reduce)` 并提供显式暂停/静音控制（WCAG 2.2.2）。
- 正文 `#4c4c4a` 在 `#eaeaea` / `#f6f6f3` 上对比度 `> 7:1`，主文字 `#050505` 对比度 `> 16:1`，全站响应式适配 `1440px` 宽屏至 `390px` 移动端零横向溢出。
