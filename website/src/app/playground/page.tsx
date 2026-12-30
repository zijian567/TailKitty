import type { Metadata } from "next";
import { PlaygroundApp } from "@/components/playground-app";

export const metadata: Metadata = {
  title: "TailKitty 互动沙盒与骨骼帧表 — 纯 Rust 桌面鼠标宠物",
  description:
    "在浏览器中直接试玩 TailKitty 的纯 Rust WebAssembly 桌面猫引擎：3D 球形毛线球、11 格互动动作栏、meow.txt 桌面文件拖拽与 16 段骨骼帧表检视器。",
  alternates: {
    canonical: "/playground",
  },
  openGraph: {
    type: "website",
    url: "https://tailkitty.xmqinghe.com/playground",
    siteName: "TailKitty",
    title: "TailKitty 互动沙盒与骨骼帧表 — 纯 Rust 桌面鼠标宠物",
    description:
      "在线试玩黑猫、橘猫与奶牛猫的实时跟鼠、拍击毛线球、拖拽桌面文件及 16 段 3D 骨骼帧表检视器。",
    images: [
      {
        url: "/brand/og-cover.png",
        width: 1200,
        height: 630,
        alt: "TailKitty WebAssembly 互动沙盒与骨骼帧表",
      },
    ],
  },
  twitter: {
    card: "summary_large_image",
    title: "TailKitty 互动沙盒与骨骼帧表 — 纯 Rust 桌面鼠标宠物",
    description:
      "在线试玩黑猫、橘猫与奶牛猫的实时跟鼠、拍击毛线球与 16 段 3D 骨骼帧表检视器。",
    images: ["/brand/og-cover.png"],
  },
};

export default function PlaygroundPage() {
  return <PlaygroundApp />;
}
