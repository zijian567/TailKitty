# PawCursor M0 基线与过渡版本验收报告（修订版）

> **阶段**：M0（现有 Tauri v2 Release 实机对照组 + 主窗关闭即销毁 + 跨屏代际与输入归一化先修）  
> **实测硬件**：Apple M5 Pro (`arm64`)，macOS 27.0.1 (`26A434`)，3456 × 2234 Retina 显示屏  
> **构建产物**：`src-tauri/target/release/bundle/macos/PawCursor.app`（`10.71 MiB`，`dist/` `624 KB`）  
> **平台覆盖声明**：本机为 macOS arm64，已完整实测 macOS 四状态 + WindowServer 增量；**Windows Release 基线与 DWM 增量标为 `PENDING（需 Windows 实体机 / CI 环境补测）`**，不虚构未测数据。

---

## 1. M0 落地与 GPT-6.3 首轮审查修复汇总

1. **主窗异步生命周期状态机与关闭销毁**（[src-tauri/src/lib.rs](../src-tauri/src/lib.rs), [src-tauri/tauri.conf.json](../src-tauri/tauri.conf.json)）：
   - `MainWindowState`（`Closed / Creating / Open / Closing / ReopenPending`）合并并发打开请求、处理关闭中重开、拒绝退出期重建；通过 `tauri::async_runtime::spawn` 脱离同步事件回调动态建窗，避免 Windows WebView2 死锁；
   - `--background` 在 macOS 启动时切 `ActivationPolicy::Accessory` 避免抢前台；关闭 `main` 时销毁其 WebView，`RunEvent::ExitRequested` 在 `!quit_requested` 时保活托盘与覆盖层；`overlay` 拦截 `CloseRequested` 仅 `prevent_close()` 不擅自隐藏。
2. **严格 `displayEpoch` 单调隔离、混合 DPI 逻辑定位与暂停基线恢复**（[src-tauri/src/tracker.rs](../src-tauri/src/tracker.rs), [src/views/DesktopOverlayView.tsx](../src/views/DesktopOverlayView.tsx)）：
   - `display_epoch` 由 `AppState` 原子共享并随 `get_cursor_snapshot` 与 `paw://cursor` 同步下发；视图端先注册事件监听再拉取快照，严格丢弃 `evEpoch < activeEpoch` 旧包，换代时清屏重置并继续消费同包有效输入；
   - macOS 跨混合 DPI 屏移动 `overlay` 改用目标屏逻辑坐标 `LogicalPosition/LogicalSize`，重配失败时停止发出错位坐标；
   - 暂停恢复时 tracker 重新采样物理按键作为基线（杜绝伪点击边沿），前端清零 `desktopDragOrigin` 与所有瞬态交互。
3. **跨屏硬重置与输入归一化**（[src/engine/controller.ts](../src/engine/controller.ts)）：
   - `cancelAllTransientInteractions()` 与 `resetForMonitorChange()` 完整清零 `lastEvaluatedPose`、`blendFromPose`、`grabScreenTarget`、`grabBlend`、`rapidClickQueue`、`clickRipples`、`worldHit` 与滚动状态，并为 `worldHit` 补齐局部脏矩形；
   - 光标速度改用线性插值固定 24ms 窗口 + 时间常数为 14ms 的采样率无关 EMA（含微抖回零衰减与时钟回退重置）；笔画手势用真实起止时间与完整笔画集分类（125/500/1000Hz 统一判定）；滚轮改为有符号累计并在统一积分点处理启停、反向过零制动与微量累计。
   - **已知现网限制（将在 M1 原生输入层替换）**：当前 v1 `tracker.rs` 在 macOS 仍以 ≥65ms 周期合成固定正值 `+12` 滚轮、Windows 滚轮为 `0`，因此有符号滚轮拆包目前在引擎层通过确定性单测验证，真实 OS 滚轮增量将在 M1 接入 `CGEventTap` / Raw Input。
4. **自动化回归测试**：[scripts/test-engine.mjs](../scripts/test-engine.mjs)（已改用 `fileURLToPath` 兼容 Windows 路径）共 **16 / 16 全部通过**，覆盖全部 12 项历史回归 + `M0-01`（命中帧跨屏零幽灵 `worldHit`/抓取残留）、`M0-02`（125–1000Hz 速度/微抖衰减/时钟回退/1200px/s 摇晃一致判 `spin-and-fall`）、`M0-03`（前向/反向/微量滚轮拆包恒等）、`M0-04`（暂停快恢复零旧波纹与滚轮残留）。

---

## 2. 真实 macOS Release 四状态基线数据（含 WindowServer 增量）

> **WindowServer 无应用基线**（应用未运行，连续采样 4.0s）：`RSS = 177.36 MiB` | `CPU = 224.3 ms/s`（包含桌面常驻环境本底）。  
> 下表每项连续采样 `5.02s`，分别统计整应用总 RSS、总 Physical Footprint（`vmmap --summary`）、总 CPU `ms/s` 以及同期 WindowServer 相对无应用基线的增量。

| 测试状态 | 进程数 | 动画状态说明 | 应用总 RSS | 应用总 Physical Footprint | 应用总 CPU | WindowServer RSS 增量 | WindowServer CPU 增量 |
| :--- | :---: | :--- | ---: | ---: | ---: | ---: | ---: |
| **State A：双窗冷启动**（`main` + `overlay`） | 5 | 双 WebView 存活（注：`main` WebContent 采样尾段与自动关窗接近，其 `vmmap` 返回 0，真实 Footprint 更高） | 501.75 MiB | ≥436.20 MiB（实测初版未关窗时 602.39 MiB） | 197.3 ms/s | **+22.73 MiB** | **+252.0 ms/s** |
| **State B：同进程关闭 `main` 后**（`main.close()` 销毁） | 4 | 同进程确认存活；`main` WebContent（106.8 MiB RSS）已退出，仅 `overlay` + 托盘 | 397.91 MiB | 388.95 MiB | 169.4 ms/s | **+4.61 MiB** | **+210.0 ms/s** |
| **State C：`--background` 静默冷启动** | 4 | 无 `main`，`overlay` 静置待机/端坐过渡态 | 375.22 MiB | 374.05 MiB | 183.2 ms/s | **+6.12 MiB** | **+213.8 ms/s** |
| **State D：`--background` 120Hz 连续追随活跃负载** | 4 | 合成 120Hz 8 字轨迹持续驱动全屏 `overlay` 追随 | 371.62 MiB | 355.46 MiB | **187.3 ms/s** | **+6.31 MiB** | **+138.3 ms/s** |

### State D（120Hz 活跃态）逐进程明细

| 进程 | RSS | Physical Footprint | CPU |
| :--- | ---: | ---: | ---: |
| `pawcursor` 主进程 | 100.06 MiB | 25.50 MiB | 41.8 ms/s |
| `com.apple.WebKit.WebContent` (`overlay`) | 223.12 MiB | 198.60 MiB | 91.6 ms/s |
| `com.apple.WebKit.GPU` | 33.48 MiB | 125.50 MiB | 53.8 ms/s |
| `com.apple.WebKit.Networking` | 14.95 MiB | 5.86 MiB | 0.0 ms/s |
| **WebContent + GPU 两项小计** | **256.60 MiB** | **324.10 MiB** | **145.4 ms/s** |
| **整应用四进程合计** | **371.62 MiB** | **355.46 MiB** | **187.3 ms/s** |

---

## 3. M0 实测结论与门禁状态

1. **同进程关闭 `main` 确实释放资源**：实测同进程调用 `main.close()` 后，应用保持后台常驻，第 2 个 `WebKit.WebContent` 进程彻底退出，应用 RSS 下降 **103.84 MiB**，WindowServer RSS 增量从 **+22.73 MiB 降至 +4.61 MiB**。
2. **现有 WebView 架构距离目标差距超过一个数量级**：仅运行单个全屏 `overlay` 在 120Hz 活跃追随时，仅 `WebContent + GPU` 两项即占 **324.10 MiB Physical Footprint / 145.4 CPU ms/s**，四进程总计 **355.46 MiB / 187.3 CPU ms/s**（外加 WindowServer +138 ms/s 级合成开销），远超纯 Rust v2 目标（私有内存 ≤ 25–40 MiB、活跃 CPU ≤ 50 ms/s）。
3. **遗留待补项**：Windows Release 四状态 + DWM 基线将在 Windows 实体机 / GitHub Actions Windows runner 上补测。
