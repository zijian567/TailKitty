# PawCursor v2 纯 Rust 跨平台原生架构设计规范（RFC v2.1 — 红蓝终审冻结版）

> **状态**：✅ **FROZEN / 架构定案（两轮 GPT-6.3 Astra 红蓝对抗收敛，已完整闭环条款 F1–F5）**  
> **演进脉络**：`v1.0 (wgpu GPU SDF)` → 红队首轮实证爆破（6 靶点 + 10 隐性炸弹）→ `v2.0 (Rust CPU + tiny-skia)` → 红队二轮深度核验（2 项逻辑实测反例 + 3 项 OS 契约修正 + F1–F5 签字条件）→ **`v2.1 冻结实施规范`**。  
> **目标平台**：macOS（Universal arm64+x86_64，Developer ID 公证首发）+ Windows（x64 单文件 `.exe` / `.msi`，PerMonitorV2 DPI）。  
> **产品范围声明（Scope Addendum）**：v2 定位为 **桌面常驻轻客户端**（系统托盘 + 6 项核心偏好设置 + 桌面宠物全局互动）。原 [PRD.md](./PRD.md) 的 Web `Play` 沙盒、假 Finder 文件互动、`Sprite sheet` 骨骼检视器与 Linux X11 不纳入 v2 首发主包（`paw-core` 保留 `yarn.rs` 与全套 12+ 引擎回归测试）。

---

## 1. 最终共识技术栈与明确排除项

### 1.1 冻结技术栈

| 模块 | 最终冻结方案 | 核心依据 |
| :--- | :--- | :--- |
| **应用主体** | 纯 Rust，原生平台 API，**单一原生事件循环统一所有权** | 消除 `winit`/`tao`/子 crate 事件循环与 Raw Input 抢占冲突 |
| **`paw-core`** | `f64` 物理/状态机/骨骼/IK + 注入式确定性 `Clock` & 种子 `Rng` + 输入归一化器 + `yarn.rs` | 与 TS IEEE-754 数值对齐，保证黄金回放可复现 |
| **`paw-render`** | 96×96 九分区角色局部 SDF + 排除式深度遮挡 + 固定边表 Marching Squares + 双缓冲 Taubin + **`tiny-skia` 按 DPI 局部光栅化** | 100% 保留九分区排除式遮挡语义（避免 GPU 单层深度 6,774 次漏遮挡） |
| **macOS 呈现** | Nonactivating `NSPanel`（layer-hosting `NSView` + 内容子 `CALayer`）；**`CGImage` 为正确性基线，3-slot `IOSurface` 进入 M1 竞测** | 有界三槽状态机，凭实机 Instruments 数据决定是否晋升默认 |
| **Windows 呈现** | PerMonitorV2 + 分层透明 `HWND`（`WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE`）+ 预乘 BGRA DIB + **`ULW` / `ULWIndirect`** | 无 GPU 设备依赖、单次调用位置/像素一致；M1 实测超阈值才触发调查，DComp 为独立实验后端、禁止自动切轨 |
| **窗口与层级模型** | 统一 **Window Coordinator** 协调三逻辑层（前景 `WorldHit` > 主体 `PetWindow` > 背景 `WorldFx`）+ `display_epoch` 代际号 | 解决 224–800px 特效越界、避免跨窗迁移闪烁、杜绝跨屏残留 |
| **全局输入** | **macOS**：`NSEvent` 全局+本地监听为主，Session 级 Listen-Only `CGEventTap` 可选增强 + 轮询兜底；**Windows**：唯一 `HWND_MESSAGE` 注册 `RIDEV_INPUTSINK` Raw Input + 系统光标位置 + 真实顶层窗承接广播与 WTS 会话通知 | 零钩子超时风险、规避 `HWND_MESSAGE` 收不到广播消息的坑、避免 UIPI 误判 |
| **偏好设置窗（U2 冻结）** | **macOS AppKit 原生控件 + Windows Win32 Common Controls v6（PerMonitorV2）**，仅宠物预览与毛色色板做局部 `tiny-skia` 自绘 | 原生 CJK 排版、IME、VoiceOver/Narrator 可访问性与高 DPI 零自研债 |
| **离线音频** | `cpal` + `rtrb` 无锁队列 + `27Hz` 呼噜/三共振峰 DSP；静默 3 秒 **drop 流** 释放硬件 + 默认输出设备变更通知 | 避免 `pause()` 不释放硬件与蓝牙耳机切换静默 |
| **帧率调度** | 活跃跟随可用显示刷新率；静止端坐 `15–30Hz`；深睡呼吸 `10–15Hz`；暂停/锁屏/熄屏 **`0Hz`** | 兼顾深睡呼吸/梦中耳动视觉语义与休眠零功耗 |

### 1.2 明确排除（v2 首版不做）
- 主渲染链 `wgpu`、WGSL、GPU SDF（仅当未来出现多宠同屏、重粒子/光照或 M1/M3 实测确认光栅化为不可消除瓶颈时，才单独立项对照实验）。
- 常驻 WebView 或按需 WebView 设置窗。
- 自研通用 GUI 软件渲染后端（已正式否决 `egui + tiny-skia` 软渲染方案 U1）。
- 无上限 Surface 池、无上限临时窗口、未公开系统 API（含 Windows 未公开暗色 `UxTheme` 序数、macOS 私有 `setContentsChanged`）。
- 未经实测的“端到端零拷贝”“整链零分配”“全采样率数学完全一致”和“跨窗口原子性”承诺。

---

## 2. 终审补齐的五大硬条款（F1–F5）

### 条款 F1：数值精度、确定性、字形与分配预算

1. **SDF 精度契约（封堵 611 万次查询中的 2 例遮挡翻转）**：
   - 九分区距离场与深度场存储允许使用 `f32`（固定 756 KiB 连续缓冲）；
   - **网格寻址、坐标除法、舍入（严格复刻 JS `Math.round` / 边界裁切语义）与 `isOccluded()` 关键离散阈值比较保持 `f64`**，防止寻址落格偏移引起条纹切段拓扑翻转。
   - 将红队二轮实测出的两个临界反例永久纳入回归集：
     - `orange-tabby` / `wake-up` / `left` / `phase = 77/256`
     - `orange-tabby` / `purr-and-turn` / `up-left` / `phase = 2/256`
2. **叫声与特效预制矢量字形全覆盖**：
   - 严格对齐 [species.ts](../src/engine/species.ts) 全部真实叫声（`MEOW`、`WOOF`、`ARF`、`YAP`、`PEEP`、`THUMP`）及附加符号（`!`、`Z`、`z`），采用预制矢量路径绘制并保留按宽度缩放气泡与三帧轮廓微抖，不依赖外部字体。
3. **分配预算分层承诺**：
   - **自研引擎热路径**（`paw-core` 步进、`paw-render` SDF 求值、固定边索引 Marching Squares、双缓冲 Taubin、条纹切段、遮挡查询）承诺 **0 热堆分配**；
   - **完整光栅化链路**（含 `tiny-skia` `stroke_path` 宽描边扩展路径与平台提交）单独设每帧分配次数/字节上限，在 M3 用自定义全局分配计数器验收。

---

### 条款 F2：双端呈现契约与所有权状态机

#### macOS 呈现（CGImage 基线 + IOSurface 竞测）
- **基线实现**：Nonactivating `NSPanel` + 正确初始化顺序的 layer-hosting `NSView`（先 `setLayer` 再 `setWantsLayer(true)`）+ 禁用隐式动画的内容子 `CALayer` + 预乘 BGRA `CGImage`（有限缓冲池 + `CGDataProvider` 释放回调回收）。
- **竞测实现（3-slot `IOSurface`）**：
  - 仅在 M1 实机通过动态像素、跨屏、换档、Display P3/sRGB 色彩一致性与 WindowServer 内存增量全部对比且显著胜出后，才允许晋升为默认实现；不写“零像素拷贝”绝对承诺。
  - 显式设置 `kIOSurfaceColorSpace`（sRGB）；`tiny-skia` 输出已预乘 RGBA，仅原地交换 R/B 禁止重复预乘，透明区清零；严格按 `IOSurfaceGetBytesPerRow()` 处理行跨度对齐（不假设紧排 `width × 4`）。
  - **有界三槽状态机**（绝不依赖 `CATransaction` completion 释放、禁用私有 `setContentsChanged`、禁止对同一 Surface 盲调 `setNeedsDisplay()`）：
    ```text
    FREE ──(单写者独占)──▶ WRITING ──(IOSurfaceUnlock)──▶ READY
      ▲                                                     │
      │                                              (主线程赋给CALayer)
      │                                                     ▼
    RETIRED ◀──(被后继Surface替换)──────────────────── PRESENTED
      │
      └──(无待提交引用 && !IOSurfaceIsInUse)──▶ FREE
    ```
  - 三槽全忙时保留最新状态并跳过本次渲染，**禁止无限申请临时槽**；分档/DPI 重建池时新旧缓冲短暂共存峰值（`576² @2x` 达 `30.38 MiB`）必须纳入内存峰值预算。

#### Windows 呈现（ULW / ULWIndirect 主路径 + DComp 独立实验后端）
- 窗口样式强制包含 `WS_POPUP | WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE`（绝不混用 `SetLayeredWindowAttributes`）。
- 按帧变化类型分级提交，最小化提交载荷：
  - 内容与位置均未变：**0 提交**；
  - 仅移动、像素完全未变：`UpdateLayeredWindow`（`hdcSrc = NULL, psize = NULL, dwFlags = 0`）；
  - 同尺寸局部像素变化：`UpdateLayeredWindowIndirect` + `prcDirty`（取新旧包围盒并集 + 描边/AA 余量，先清空旧像素，禁止对未重绘的 BGRA 保留区重复交换 R/B）；
  - 首帧/换档/DPI 变更/大幅变化：全量 `UpdateLayeredWindow(..., ULW_ALPHA)`。
- **1.2ms 调查红线与 DComp 隔离**：M1 实测 Windows 200% DPI / 120Hz 提交 P95 超过 `1.2ms` 仅触发性能调查（依次排查分档、局部脏区、换档滞回与调度），**禁止自动切换至 `IDCompositionSurface`**；若确需引入 DComp，必须单独立项重新通过 DXGI/D3D11 设备生命周期、穿透安全、资源预算与位置同步的完整平台验收。

---

### 条款 F3：统一窗口协调器、三层绘制顺序与 `display_epoch`

1. **三逻辑层与唯一归属**：
   - 保持现有渲染前后顺序：**前景层（越界 `WorldHit` 击打线） > 主体层（`PetWindow`：宠物、阴影、气泡、爱心、Zzz、星星、额头转圈、贴身波纹与贴身击打线） > 背景层（越界点击波纹 + `28×28` 目标环）**。
   - **唯一归属铁律**：点击波纹与击打线在**创建瞬间**根据完整生命周期最大包围盒决定归属 `PetWindow` 还是 `WorldFx`，生命周期内**绝不跨窗迁移**，彻底消除双窗叠透或闪烁。
   - 所有透明窗均采用**独立受控顶层窗**（Windows 禁止设为 Owned Window 避免反转 Z-order；macOS 禁止 `addChildWindow` 避免父窗移动拖走世界坐标波纹），由单一 **Window Coordinator** 用非激活方式维护相对层级。
   - `PetWindow` 采用分档滞回尺寸池 `192 / 256 / 320 / 384 / 480 / 576`（逻辑 px），扩容即时、缩容延迟数秒；`WorldFx` 有界窗口池（上限 ≤ 3 个，空闲立即隐藏并回收缓冲）。
2. **`display_epoch` 代际隔离与完整瞬态清理（封堵跨屏幽灵拍爪）**：
   - 显示环境键纳入 `(monitor_id, physical_rect, scale_factor_milli, color_space_id)`；发生跨屏、DPI 改变、显示器热插拔、锁屏或休眠唤醒时递增全局 **`display_epoch`**。
   - 触发 `cancelTransientInteractions()` **一次性清空全部瞬态状态**：`rapidClickQueue`、`queuedClick`、`clickRipples`、`strikeScreenPt`、进行中的抓取/拖拽、摇晃笔画缓存与所有旧 `display_epoch` 的待提交渲染任务。
   - macOS 刷新调度：`NSWindow.displayLink` 仅在 macOS 14+ 且窗口挂在活跃显示器时可用（低版本及无屏/唤醒恢复路径不得依赖单窗回调，需保留独立定时器/电源恢复入口）；Spaces 与全屏行为按系统版本实测 `canJoinAllSpaces` / `fullScreenAuxiliary` / `canJoinAllApplications` 组合。

---

### 条款 F4：输入契约与偏好设置窗（含 14 字段配置兼容映射）

#### 全局输入来源分工与测试域
- **Windows**：
  - 唯一隐藏 `HWND_MESSAGE` 注册 `RIDEV_INPUTSINK` 鼠标 Raw Input，仅提取按键事件、有符号滚轮增量与高频运动时间戳；**严禁累加 `RAWMOUSE` 相对位移充当屏幕坐标**。
  - 系统光标绝对坐标统一由主循环读取 `GetCursorPos`（经 PerMonitorV2 显示器映射换算为逻辑坐标），避免与系统鼠标加速曲线脱节。
  - 系统广播消息（`WM_DISPLAYCHANGE`、`WM_POWERBROADCAST`、`WM_DPICHANGED`）与 `WTSRegisterSessionNotification`（锁屏/切换用户）统一挂载到**真实顶层协调窗口**，不得挂在 `HWND_MESSAGE`。
- **macOS**：
  - 首选 `NSEvent` 全局 + 本地鼠标监听，按需启用 Session 级 Listen-Only `CGEventTap`（处理 `kCGEventTapDisabledByTimeout` / `ByUserInput` 自恢复），权限不足或掩码被清零时平滑降级采样；坐标换算严格以 `NSScreen.screens[0]` 高度翻转 Quartz Y 轴并扣除窗口高度。
- **输入归一化与可验证测试域**：
  - 同一物理事件禁止经多个来源重复计入；滚轮按有符号单位累计并区分步进滚轮/触控板精细滚动/惯性滚动。
  - 采样率一致性验证限定在**奈奎斯特可观测测试域**内（常规移动速度 50–2,000 px/s、往返周期 ≥ 80ms、幅度 ≥ 40px 的可重放轨迹集）：125Hz / 500Hz / 1,000Hz 速度估算误差 `< 5%`，摇晃分类一致，滚轮拆包总冲量一致。

#### 偏好设置窗（冻结 U2）与 14 字段兼容映射
- **UI 实施边界**：macOS 采用 AppKit 原生标准控件，Windows 采用 Win32 + Common Controls v6（PerMonitorV2，不碰未公开暗色 API）；仅宠物实时预览视口与毛色色板局部用 `tiny-skia` 自绘（色板补齐可访问名称、焦点与键盘操作）；逻辑初始尺寸 `440×540` 并支持字体放大与中英文重排，关闭即完整释放窗口资源。
- **v1 [settings.rs](../src-tauri/src/settings.rs) 全 14 字段兼容映射（保存新配置时严禁静默丢弃旧字段）**：

| v1 字段（14 项） | v2 归属 | 兼容策略 |
| :--- | :--- | :--- |
| `speciesId` | 设置项 ①（宠物选择）+ 托盘 | 读写，未知值消毒回退 `black-cat` |
| `customPrimaryColor` / `customSecondaryColor` / `customEyeColor` | 设置项 ②（毛色与眼色色板） | 读写，Hex 校验 |
| `size` | 设置项 ③（体型大小）+ 托盘 | 读写，范围 `0.5..=2.5` |
| `soundEnabled` / `volume` | 设置项 ④（音效开关与音量）+ 托盘 | 读写，`0.0..=1.0` |
| `paused` | 设置项 ⑤（暂停/恢复）+ 托盘/快捷键 | 读写，控制 0Hz 暂停 |
| `followSpeed` / `followDistance` / `idleSleepSeconds` | 设置项 ⑥（行为微调折叠区） | 读写，范围消毒 |
| `language` | 设置窗右上角中/英切换 | 读写，`zh` / `en` |
| `showPointerDot` | 兼容保留（设置项 ⑥ 可选开关） | 完整透传读写，不丢失 |
| `showBones` | 仅调试兼容字段（不在 v2 UI 暴露） | 反序列化保留并原样写回磁盘 |

---

### 条款 F5：M1 四类动态压测负载与分层性能门禁

#### M1 必须实跑的 4 类真实负载（禁止仅用静态预渲染帧签字）
1. **L1 仅移动**：固定透明像素、仅移动窗口（验证 `ULW` 无源 DC 移动与 `CALayer` 位移开销）。
2. **L2 全动态像素**：每帧变化的透明内容 + 递增帧号（覆盖 192 / 256 / 384 / 576 全档位，击穿系统内容复用假象）。
3. **L3 换档与 DPI 重建**：连续触发 `192 ↔ 576` 分档切换、跨混合 DPI 屏、同屏修改缩放倍率（验证峰值内存与零泄漏）。
4. **L4 多窗并发**：`PetWindow` + 远端点击波纹 `WorldFx` + `28×28` 目标环并发移动与提交。

#### 分层验收指标（全部在双端 Release 构建分 P50 / P95 / P99 实测）

| 维度 | 验收门槛 | 口径说明 |
| :--- | :--- | :--- |
| **进程私有内存（无设置窗）** | 目标 ≤ **25 MiB**，首轮上限 ≤ **40 MiB** | macOS `vmmap`/VM Tracker；Windows Private Bytes |
| **共享表面 / WindowServer / 峰值内存** | **单独记录并写入报告**（含 576 档池重建双份峰值） | 严禁把共享表面或 GPU 增量隐藏在私有内存之外 |
| **整进程活跃 CPU** | 平均 ≤ **50 CPU ms/s**（120Hz 下全进程均值 ≤ **0.417ms/帧**） | 明确区分「整进程 CPU 均值」与「默认体型渲染 P95 ≤ 0.6ms」 |
| **单帧提交墙钟耗时** | 独立打点记录呈现 API 墙钟耗时（Windows ULW 1.2ms 调查线） | 与纯 CPU 渲染耗时分离统计 |
| **输入延迟（明确起止点）** | 从 **OS 事件原始时间戳** 到 **应用完成像素提交** 独立统计 P50/P95/P99 与丢帧率（不做 `<8.3ms` 无条件绝对承诺）；光学端到端争取 P95 ≤ **25ms** | 严禁从渲染线程取队列时才开始计时 |
| **分级刷新率** | 暂停/锁屏/熄屏 **0Hz**；深睡 **10–15Hz**；静止 **15–30Hz**；活跃跟屏 | Instruments Energy Log / Windows WPA |
| **穿透与稳定** | 穿透失败 **0 次**；24h 跑测零泄漏、零幽灵拍爪、零音频静音 | 含休眠唤醒、热插拔、蓝牙切流、锁屏、远程桌面 |
| **最终包体** | 签名公证后实际称重（目标 macOS Universal ≤ 8 MB、Win x64 ≤ 6 MB） | CI 真实产物验收 |

---

## 3. 风险前置实施里程碑（合计 28–43 人日 + 3 人日风险储备 = 28–46 人日）

```text
M0 现有 Tauri 基线与主窗按需销毁 (2–3 人日)
 │  └─ 退出：产出 macOS/Win 现有 Release 内存、CPU 与合成增量对照组
 ▼
M1 双端原生 CPU 透明窗口与 4 类动态负载实机原型 (4–6 人日)
 │  └─ 退出：L1–L4 全通过、穿透 0 失败、定夺 macOS CGImage/IOSurface 与 Win ULW/ULWIndirect
 ▼
M2 确定性参考引擎、输入归一化与跨屏回归底座 (3–4 人日)
 │  └─ 退出：TS 双实例 5,000 帧误差=0；125/500/1000Hz 测试域一致；`display_epoch` 清空 `rapidClickQueue`
 ▼
M3 paw-core + paw-render CPU 完整迁移 (10–15 人日)
 │  └─ 退出：全部 12+ 回归与黄金回放 < 1e-4；含 2 例临界遮挡 0 分歧；7 动物×8 方向与 6 叫声视觉对齐
 ▼
M4 音频、托盘、U2 原生设置窗与系统生命周期 (5–8 人日)
 │  └─ 退出：27Hz 呼噜/共振峰 + 设备热切换；14 字段无损兼容；U2 设置窗开关 20 次无泄漏
 ▼
M5 双端签名、公证、24h 压测与发布验收 (4–7 人日)  [+ 3 人日跨平台疑难风险储备]
    └─ 退出：全部 F5 实测指标签字通过，产出正式 Release
```

---

## 4. 红蓝对抗签署记录

- **Round 1（GPT-6.3 Astra 红队）**：否决 `wgpu` 必选底座；以实测数据击穿单层深度遮挡（6,774 次分歧）、固定 384 窗（224–800px 越界）、DComp `Present+Commit` 伪原子性与 1,000Hz 鼠标速度归零；推荐「纯 Rust + 局部 96×96 SDF + `tiny-skia` + 原生透明窗口」。
- **Round 2（GPT-6.3 Astra 终审）**：给出 **`APPROVED WITH CONDITIONS`**，补充 611 万次 `f32` 寻址翻转反例、`rapidClickQueue` 跨屏幽灵拍爪、`IOSurface` 三槽协议、`ULWIndirect` 分级提交、`U2` 原生设置窗与三层 Window Coordinator，列出 F1–F5 终审硬条款。
- **v2.1 冻结确认**：条款 **F1–F5 已 100% 写入本规范**，总体技术路线与实施顺序（M0→M5）正式冻结；允许随时启动 **M0 / M1** 实机验证，**M3 全量迁移严格等待 M1 与 M2 退出门禁通过后再启动**。
