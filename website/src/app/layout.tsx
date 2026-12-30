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
  metadataBase: new URL("https://tailkitty.xmqinghe.com"),
  title: "TailKitty — 给你的鼠标一点喵格 | 纯 Rust 原生桌面宠物",
  description:
    "TailKitty 是一只住在桌面鼠标旁的纯 Rust 白边贴纸猫（macOS & Windows）。零浏览器内核，内存仅约 19.6 MB，内置黑猫、橘猫、奶牛猫、15 套配色、16 段程序化动作与离线 27 Hz 呼噜音效。",
  alternates: {
    canonical: "/",
  },
  icons: {
    icon: "/brand/icon.png",
    apple: "/brand/icon.png",
  },
  openGraph: {
    type: "website",
    url: "https://tailkitty.xmqinghe.com/",
    siteName: "TailKitty",
    title: "TailKitty — 给你的鼠标一点喵格 | 纯 Rust 原生桌面宠物",
    description:
      "纯 Rust 打造的白边贴纸桌面猫（支持 macOS Universal 4.75 MB & Windows x64 822 KB）。内置黑猫、橘猫、奶牛猫与在线 WebAssembly 互动沙盒。",
    images: [
      {
        url: "/brand/og-cover.png",
        width: 1200,
        height: 630,
        alt: "TailKitty — 纯 Rust 原生跨平台桌面鼠标宠物",
      },
    ],
  },
  twitter: {
    card: "summary_large_image",
    title: "TailKitty — 给你的鼠标一点喵格 | 纯 Rust 原生桌面宠物",
    description:
      "纯 Rust 打造的白边贴纸桌面猫（macOS Universal 4.75 MB & Windows x64 822 KB），支持在线 WebAssembly 沙盒实时试玩。",
    images: ["/brand/og-cover.png"],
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
