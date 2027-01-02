---
workflow: general-video
flow: automation
storyboard: no
message: "TailKitty 用纯 Rust 把一只 19.6 MB 超轻、零打扰、离线发声的白边贴纸猫养在你的鼠标旁"
destination: website-hero
aspect: 1920x1080
language: zh
length: 30s
angle: interactive-product-showcase
---

## Intent

为开源纯 Rust 桌面鼠标宠物 TailKitty v2.0 制作一支 30 秒 1920×1080 高清产品宣传片（采用自动流水线直接合成交付）。视觉延续官网与原生应用标志性的暖灰桌面（`#eaeaea`）、模切贴纸卡（`#f6f6f3`）、墨黑字标（`#050505`）与暖琥珀圆垫（`#e9b53a`），由放大版 macOS 指针串联五幕连贯镜头。

## Assets

- ../../website/public/wasm/paw_wasm.wasm — 真实桌面端 Rust `paw-core` + `paw-render` + `paw-audio` 编译产物，用于离线烘焙 2x 视网膜序列帧与 44.1 kHz 真实音效。
- ../../assets/screenshots/website-hero.png — 官网首页实机画面参考。

## Customizations

- 使用 `oversized-cursor` 放大版 macOS 鼠标指针作为贯穿全片的因果触发主角（点击唤醒喵叫、拍爪、滚轮翻滚、拍毛线球、切换配色、开启 2.5D 骨骼透视、点击免费下载）。
- 全部转场由 `motion-doctrine` 的 `ledger.json` + `seam-stamp.mjs` 统一生成并通过 `seam-gate.mjs` 校验。
- 嵌入 `paw-audio/src/dsp.rs` 离线合成的真实三色音高猫叫、27 Hz 呼噜、拍爪、翻滚与毛线球音效，搭配轻快暖调木琴电钢原声配乐。

## Notes

- 全程零外部网络请求（字体、序列帧、音效全部本地内联或预烘焙），确保离线渲染 100% 确定性。
