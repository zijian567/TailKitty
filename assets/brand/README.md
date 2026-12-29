# TailKitty 品牌素材

| [透明 Logo](logo.png) | [macOS 应用图标](../icons/icon.png) |
| --- | --- |
| <img src="logo.png" width="160" alt="黑猫抱着鼠标箭头"> | <img src="../icons/icon.png" width="180" alt="暖黄色圆角方形上的 TailKitty"> |

[菜单栏图标](../icons/tray.png) 使用 44 × 44 像素的黑色透明模板，由 macOS 按菜单栏颜色着色。[Windows 图标](../icons/icon.ico) 包含 16、24、32、48、64、128、256 像素七个尺寸，供程序、偏好设置和系统托盘共用。

在装有 Xcode 命令行工具的 Mac 上，从仓库根目录运行 `python3 scripts/gen-icons.py` 可由透明 Logo 重建图标。日常构建直接使用仓库里的资源。打包时 macOS 从 1024 像素的应用图标生成 ICNS，Windows 将 ICO 嵌入程序。更换 Logo 时使用不小于 1024 × 1024 像素的方形透明 PNG，菜单栏的独立轮廓在 `scripts/render-icons.swift` 中。

<details>
<summary>Logo 原图生成记录</summary>

使用内置 ImageGen 从文字生成单张透明底图。下方为原始提示词，后续打包不需要联网生成。

Create one original, production-ready standalone mascot logo mark on true transparent background for TailKitty, a delightful Mac cursor companion. Square image, full mascot isolated, tightly fitted, uncut, just 5% transparent padding. The graphic is a very cute solid ink-black kitten enthusiastically hugging a large white computer mouse arrow pointer to its chest with two little black paws. Intentional professional minimal kawaii vector design with warm character, clean bold rounded shapes, beautiful silhouette and very few details, immediately readable even tiny. Kitten has a big round soft wide head merging into a small plump rounded body, two unmistakable pointy rounded cat ears, small warm apricot pink inner ears, two very clear oval buttery cream eyes with dark round pupils looking at us and tiny highlights, a tiny peach-pink nose and subtle sweet happy mouth. A single thick curled black tail on the viewer's right curves upward in a hook near the cheek with a rounded tip. Huge iconic normal white computer cursor arrow with TWO wings, straight shaft, pointing up and left, dark outline, hero object in the lower center foreground. Its white tip reaches up on the LEFT beside the kitten's cheek, away from the eyes, handle ends near bottom center. Two adorable black paws wrapping over the sides of the white arrow as if hugging, with subtle dark gray outline light on black to separate. Nicely balanced, compact almost square composition. Ink black, a hint of charcoal on upper contours for dimension, warm white, tiny warm rose accents only. Smooth flat color fills, ultra crisp graphic contours. Must look perfect placed on a warm golden yellow tile later. NO surrounding white sticker border, no drop shadow, no floor, no ground, no text/letters, no extra icons, no tile, no badge, no background behind mascot, no photorealism or fur texture. Deliver a single mascot logo with alpha.

</details>
