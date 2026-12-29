import type { Metadata, Viewport } from "next";
import { Figtree, IBM_Plex_Mono, Noto_Sans_SC } from "next/font/google";
import { LocaleProvider } from "@/components/locale-provider";
import "./globals.css";

const figtree = Figtree({
  subsets: ["latin"],
  weight: ["500", "600", "700"],
  variable: "--font-figtree",
  display: "swap",
});

const notoSansSC = Noto_Sans_SC({
  subsets: ["latin"],
  weight: ["400", "500", "700"],
  variable: "--font-noto-sc",
  display: "swap",
});

const ibmPlexMono = IBM_Plex_Mono({
  subsets: ["latin"],
  weight: ["400", "500", "600"],
  variable: "--font-ibm-plex-mono",
  display: "swap",
});

export const metadata: Metadata = {
  title: "TailKitty — 给你的鼠标一点喵格 | 纯 Rust 原生桌面宠物",
  description:
    "TailKitty 是一只住在桌面鼠标旁的纯 Rust 白边贴纸猫（macOS & Windows）。零 WebView，仅 4.46 MB / 18.69 MiB 内存，内置黑猫、橘猫、奶牛猫、16 段程序化骨骼动作与离线 27 Hz 呼噜合成。",
  icons: {
    icon: "/brand/icon.png",
    apple: "/brand/icon.png",
  },
};

export const viewport: Viewport = {
  themeColor: "#eaeaea",
};

export default function RootLayout({
  children,
}: Readonly<{
  children: React.ReactNode;
}>) {
  return (
    <html
      lang="zh-CN"
      className={`${figtree.variable} ${notoSansSC.variable} ${ibmPlexMono.variable}`}
    >
      <body className="antialiased">
        <LocaleProvider>{children}</LocaleProvider>
      </body>
    </html>
  );
}
