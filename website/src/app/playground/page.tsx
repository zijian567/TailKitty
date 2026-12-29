import type { Metadata } from "next";
import { PlaygroundApp } from "@/components/playground-app";

export const metadata: Metadata = {
  title: "TailKitty Playground & Sprite Sheet — 互动沙盒与骨骼帧表",
  description:
    "在浏览器中直接试玩 TailKitty 的纯 Rust WASM 桌面猫引擎：3D 球形毛线球、11 格互动船坞、meow.txt 桌面文件与 16 段骨骼帧表检视器。",
};

export default function PlaygroundPage() {
  return <PlaygroundApp />;
}
