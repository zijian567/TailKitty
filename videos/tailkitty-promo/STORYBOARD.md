---
title: "TailKitty v2.0 — 给你的鼠标一点喵格"
workflow: general-video
flow: automation
storyboard: no
mode: autonomous
format: 1920x1080
fps: 30
duration: 30
music: tactile-acoustic
---

## Video direction

整支 30 秒短片采用统一向左推进的镜头主流向（`current: LEFT`），前三次转场统一采用 `cut-the-curve LEFT` 保持视线动量不断裂，收尾第五幕采用 `inverse zoom-through`（`z: -1` 拉远落定）营造全家福抵达感。所有画面切换与交互状态均由 `7cqw` 放大版 macOS 鼠标指针的物理入场与点击触发，配合 `paw-audio/src/dsp.rs` 真实离线合成音效。

## Frame 1 — Hook & Cursor Ignition (`0.0s – 5.6s`)
- `id`: `s1-hook`
- `src`: `compositions/s1-hook.html`
- `status`: `outline`
- `duration`: `5.6`
- `rules`: `waterfall-entry` + `oversized-cursor`
- `beat`: 左侧瀑布流弹出大标题「给你的鼠标 / 一点喵格」与纯 Rust 徽章；放大版 macOS 指针从屏幕下方滑入琥珀圆垫并点击，瞬间唤醒原装黑猫弹出 `MEOW!` 漫画气泡与清脆猫叫。

## Frame 2 — 4 Core Cursor Reactions (`5.6s – 12.2s`)
- `id`: `s2-reactions`
- `src`: `compositions/s2-reactions.html`
- `status`: `outline`
- `duration`: `6.6`
- `rules`: `oversized-cursor` + `staged-reveals`
- `beat`: 「每一次操作，它都有回应」——指针依次触发四格实机交互台：左键拍击（橘猫出爪）、滚轮翻滚（24 帧团身翻滚）、拍击 3D 毛线球（抛物线弹跳 + 奶牛猫双爪扑击）、轻晃呼噜（27 Hz 呼噜与飘浮爱心）。

## Frame 3 — 3 Cats × 15 Coat Presets & 3-Tier Offline Synth (`12.2s – 18.4s`)
- `id`: `s3-species`
- `src`: `compositions/s3-species.html`
- `status`: `outline`
- `duration`: `6.2`
- `rules`: `oversized-cursor` + `sequenced-ui-life`
- `beat`: 「三只猫 · 15 套配色 · 离线实时合成音效」——黑猫（1.06×）、橘猫（0.91×）、奶牛猫（1.17× 正侧白斑白袜）同台动态展示；指针点击圆环色卡实时切换樱花团子、蜂蜜金与岩灰配色，下方三级独立混音器与 27 Hz 声波柱同步跳动。

## Frame 4 — Pure Rust 2.5D Rig & Featherweight Benchmarks (`18.4s – 24.4s`)
- `id`: `s4-rust`
- `src`: `compositions/s4-rust.html`
- `status`: `outline`
- `duration`: `6.0`
- `rules`: `oversized-cursor` + `stillness-before-climax`
- `beat`: 「纯 Rust 原生 · 轻到几乎感觉不到」——左侧 3D 方向圆盘上橘猫轻快漫步，指针点击「显示骨骼」按钮同帧透视 2.5D 彩色程序化骨骼与底部 8 帧序列条带；右侧实测对比卡划掉 `355 MB+` 套壳占用，定格 `19.6 MB (-94.7%)`、`0.36 ms` 单帧光栅、`0 B/帧` 零 GC 与 `360 Hz → 0 Hz` 自适应休眠。

## Frame 5 — Finale Arrival & Download CTA (`24.4s – 30.0s`)
- `id`: `s5-finale`
- `src`: `compositions/s5-finale.html`
- `status`: `outline`
- `duration`: `5.6`
- `rules`: `inverse-zoom-arrival` + `oversized-cursor`
- `beat`: 镜头拉远落定收官全家福：黑猫、橘猫与奶牛猫围绕贴有斜角胶带「TailKitty 2.0 纯 Rust!」的下载卡同台互动，展示 `免费 · MIT 开源`、`macOS 4.75 MB`、`Windows 822 KB` 与 `tailkitty.xmqinghe.com`，指针点击金色下载按钮触发尾声欢快喵叫后滑出画外。
