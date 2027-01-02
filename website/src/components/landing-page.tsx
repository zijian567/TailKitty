"use client";

import * as React from "react";
import Link from "next/link";
import {
  Check,
  Copy,
  Download,
  Globe,
  Menu,
  Pause,
  Play,
  Terminal,
  Volume2,
  VolumeX,
  X,
} from "lucide-react";
import { CatCanvas } from "@/components/cat-canvas";
import { LiveCursorCat } from "@/components/live-cursor-cat";
import { useLocale } from "@/components/locale-provider";
import {
  AmberPawIcon,
  AmberYarnIcon,
  AppleLogo,
  GitHubLogo,
  TailKittyBrandMark,
  TapeAndToyBadge,
  WindowsLogo,
} from "@/components/site-brand-mark";
import { Slider } from "@/components/ui/slider";
import { Switch } from "@/components/ui/switch";
import {
  audioSynth,
  computeEffectiveVolume,
  DEFAULT_MIXER_STATE,
  type MixerState,
} from "@/lib/audio-synth";
import {
  BENCHMARK_ROWS,
  GITHUB_RELEASES_URL,
  GITHUB_REPO_URL,
  SHA256_CHECKSUMS,
  SHORTCUTS,
  SPECIES_CATALOG,
  WIN_SHA256_CHECKSUMS,
  type ClipId,
  type SoundItemId,
  type SpeciesId,
} from "@/lib/tailkitty-data";

const HERO_CYCLE: { clip: ClipId; sound?: SoundItemId }[] = [
  { clip: "idle" },
  { clip: "meow", sound: "meow" },
  { clip: "left-paw", sound: "click" },
  { clip: "purr-and-turn", sound: "purr" },
  { clip: "roll", sound: "scroll" },
  { clip: "stretch" },
  { clip: "spin-and-fall", sound: "dizzy" },
  { clip: "sleep" },
];

const SCENE1_MOVES: {
  clip: ClipId;
  sound?: SoundItemId;
  zh: string;
  en: string;
}[] = [
  { clip: "run", zh: "漫步与飞奔", en: "Walk & run" },
  { clip: "left-paw", sound: "click", zh: "拍爪点击", en: "Paw swat" },
  { clip: "roll", sound: "scroll", zh: "滚轮翻滚", en: "Scroll roll" },
  { clip: "purr-and-turn", sound: "purr", zh: "轻晃呼噜", en: "Gentle purr" },
  { clip: "spin-and-fall", sound: "dizzy", zh: "猛晃转晕", en: "Dizzy tumble" },
  { clip: "sleep", zh: "闲置打盹", en: "Idle nap" },
];

const SOUND_SAMPLES: {
  id: SoundItemId;
  zh: string;
  en: string;
  group: "action" | "voice";
}[] = [
  { id: "click", zh: "拍爪", en: "Click", group: "action" },
  { id: "scroll", zh: "翻滚", en: "Scroll", group: "action" },
  { id: "drag", zh: "毛线", en: "Yarn", group: "action" },
  { id: "meow", zh: "猫叫", en: "Meow", group: "voice" },
  { id: "purr", zh: "呼噜", en: "Purr", group: "voice" },
  { id: "dizzy", zh: "转晕", en: "Dizzy", group: "voice" },
];

const FAQ_ITEMS = [
  {
    qZh: "TailKitty 是什么？",
    qEn: "What is TailKitty?",
    aZh: "一只由纯 Rust 原生构建的桌面白边贴纸猫。启动后它会常驻在你的鼠标指针旁，100% 鼠标点击穿透、永不抢夺当前窗口焦点，也不会遮挡你的日常工作。",
    aEn: "A native pure-Rust die-cut cat companion that lives beside your desktop cursor with 100% click-through and never steals window focus.",
  },
  {
    qZh: "支持哪些系统和芯片？",
    qEn: "Does it work on my computer?",
    aZh: "同时支持 macOS（Apple Silicon + Intel 通用包，4.75 MB）与 Windows 10 / 11（x64 免安装单文件版，压缩包仅 822 KB），原生支持多屏高分屏缩放与最高 360 Hz 刷新率。",
    aEn: "Yes — macOS Universal (Apple Silicon & Intel, 4.75 MB) and Windows 10/11 x64 (822 KB zip, single-file .exe), with multi-display DPI scaling up to 360 Hz.",
  },
  {
    qZh: "三只猫的配色和音量怎么保存？",
    qEn: "How are the 3 cats saved?",
    aZh: "黑猫、橘猫与奶牛猫各自独立记忆毛色、眼色、体型以及猫叫、呼噜、转晕音量；总开关、操作音效、跟随灵敏度与界面语言三只猫共享，切换与重启自动恢复。",
    aEn: "Black, Orange, and Cow cats each remember their own coat, eyes, size, and voice levels independently, while master sound, action SFX, follow feel, and language stay shared.",
  },
  {
    qZh: "需要付费或订阅吗？",
    qEn: "Is it free or a subscription?",
    aZh: "完全免费且以 MIT 协议开源——无订阅、无账号登录、无内购付费墙。你可以直接下载双端原生安装包，也可以从源码自由编译和扩展新猫咪。",
    aEn: "100% free and MIT open-source — no subscriptions, no accounts, and no paywalls. Download the native installers or build from source.",
  },
  {
    qZh: "会消耗很多内存或电量吗？",
    qEn: "Will it slow down my laptop?",
    aZh: "完全不捆绑浏览器内核：后台内存仅约 19.6 MB（比传统桌面宠物省 94% 以上）。静坐自动降至 20 Hz、熟睡降至 12 Hz、暂停或锁屏进入 0 Hz 零功耗休眠。",
    aEn: "Zero browser engine overhead: ~19.6 MB memory (-94.7% vs WebView apps). Scales down to 20 Hz sitting, 12 Hz asleep, and 0 Hz when paused or screen-locked.",
  },
  {
    qZh: "会联网或收集我的数据吗？",
    qEn: "Does it collect my data?",
    aZh: "绝不联网、绝无遥测。所有 16 段程序化动作与 27 Hz 呼噜、猫叫声均在本地实时离线演算，设置仅保存在你自己的电脑本地。",
    aEn: "Never. Zero network requests and zero telemetry. Every animation and every purr or meow is synthesized 100% offline on your own machine.",
  },
];

const MAC_SOURCE_CMD_ZH = `cd pawcursor-rs && cargo run --release -p paw-app

# 打包 macOS Universal (arm64 + x86_64) DMG 与校验文件
./scripts/package-macos-universal.sh
(cd dist && shasum -a 256 -c TailKitty-macos-universal.sha256)`;

const MAC_SOURCE_CMD_EN = `cd pawcursor-rs && cargo run --release -p paw-app

# Package macOS Universal (arm64 + x86_64) DMG & SHA-256
./scripts/package-macos-universal.sh
(cd dist && shasum -a 256 -c TailKitty-macos-universal.sha256)`;

const WIN_SOURCE_CMD_ZH = `cd pawcursor-rs
cargo build --release --target x86_64-pc-windows-msvc -p paw-app

# 打包单文件 TailKitty.exe 与压缩包 (PowerShell)
New-Item -ItemType Directory -Force -Path ../dist/TailKitty-win-x64 | Out-Null
Copy-Item target/x86_64-pc-windows-msvc/release/paw-app.exe ../dist/TailKitty-win-x64/TailKitty.exe
Compress-Archive -Path ../dist/TailKitty-win-x64/* -DestinationPath ../dist/TailKitty-windows-x64.zip -Force`;

const WIN_SOURCE_CMD_EN = `cd pawcursor-rs
cargo build --release --target x86_64-pc-windows-msvc -p paw-app

# Package standalone TailKitty.exe & zip archive (PowerShell)
New-Item -ItemType Directory -Force -Path ../dist/TailKitty-win-x64 | Out-Null
Copy-Item target/x86_64-pc-windows-msvc/release/paw-app.exe ../dist/TailKitty-win-x64/TailKitty.exe
Compress-Archive -Path ../dist/TailKitty-win-x64/* -DestinationPath ../dist/TailKitty-windows-x64.zip -Force`;

export function LandingPage() {
  const { locale, toggleLocale } = useLocale();
  const zh = locale === "zh";

  const [speciesId, setSpeciesId] = React.useState<SpeciesId>("black-cat");
  const [swatchBySpecies, setSwatchBySpecies] = React.useState<
    Record<SpeciesId, string>
  >({
    "black-cat": "black-default",
    "orange-cat": "orange-default",
    "cow-cat": "cow-default",
  });
  const [heroIdx, setHeroIdx] = React.useState<number>(0);
  const [activeScene1Clip, setActiveScene1Clip] =
    React.useState<ClipId>("left-paw");
  const [mixer, setMixer] = React.useState<MixerState>(DEFAULT_MIXER_STATE);
  const [cursorCatEnabled, setCursorCatEnabled] = React.useState<boolean>(true);
  const [mobileMenuOpen, setMobileMenuOpen] = React.useState<boolean>(false);
  const [installTab, setInstallTab] = React.useState<"mac" | "win" | "src">(
    "mac",
  );
  const [copiedKey, setCopiedKey] = React.useState<string | null>(null);
  const [reducedMotion, setReducedMotion] = React.useState<boolean>(false);
  const [promoMuted, setPromoMuted] = React.useState<boolean>(true);
  const [promoPlaying, setPromoPlaying] = React.useState<boolean>(true);

  const installDialogRef = React.useRef<HTMLDialogElement | null>(null);
  const promoVideoRef = React.useRef<HTMLVideoElement | null>(null);

  // Same-origin `/downloads/<filename>` serves straight from domestic container disk
  // (with automatic Next.js fallback to GitHub Releases if offline-built).
  const downloadHref = React.useCallback(
    (filename: string) => `/downloads/${filename}`,
    [],
  );

  React.useEffect(() => {
    const mq = window.matchMedia("(prefers-reduced-motion: reduce)");
    setReducedMotion(mq.matches);
    if (mq.matches) {
      promoVideoRef.current?.pause();
      setPromoPlaying(false);
    }
    const onChange = (e: MediaQueryListEvent) => {
      setReducedMotion(e.matches);
      if (e.matches) {
        promoVideoRef.current?.pause();
        setPromoPlaying(false);
      }
    };
    mq.addEventListener("change", onChange);
    return () => mq.removeEventListener("change", onChange);
  }, []);

  const togglePromoSound = () => {
    const vid = promoVideoRef.current;
    if (!vid) return;
    const nextMuted = !promoMuted;
    vid.muted = nextMuted;
    setPromoMuted(nextMuted);
    if (!nextMuted && vid.paused) {
      void vid.play().catch(() => {});
    }
  };

  const togglePromoPlay = () => {
    const vid = promoVideoRef.current;
    if (!vid) return;
    if (vid.paused) {
      void vid.play().catch(() => {});
    } else {
      vid.pause();
    }
  };

  React.useEffect(() => {
    const params = new URLSearchParams(window.location.search);
    const dl = params.get("download");
    if (dl === "mac" || dl === "win" || dl === "src") {
      setInstallTab(dl);
      installDialogRef.current?.showModal();
      window.history.replaceState(null, "", "/");
    } else if (dl === "1") {
      setInstallTab("mac");
      installDialogRef.current?.showModal();
      window.history.replaceState(null, "", "/");
    }
  }, []);

  const currentSpecies = React.useMemo(
    () =>
      SPECIES_CATALOG.find((s) => s.id === speciesId) ?? SPECIES_CATALOG[0],
    [speciesId],
  );
  const currentSwatch = React.useMemo(() => {
    const swId = swatchBySpecies[currentSpecies.id];
    return (
      currentSpecies.swatches.find((sw) => sw.id === swId) ??
      currentSpecies.swatches[0]
    );
  }, [currentSpecies, swatchBySpecies]);

  const primaryOverride = currentSwatch.id.endsWith("-default")
    ? null
    : currentSwatch.primary;
  const eyeOverride = currentSwatch.id.endsWith("-default")
    ? null
    : currentSwatch.eye;

  // Respects masterEnabled & groupEnabled switches (`audition = false`) so muting genuinely silences the page!
  const playPageSound = (item: SoundItemId, spOverride?: SpeciesId) => {
    const gain = computeEffectiveVolume(mixer, item, false);
    if (gain <= 0.001) return;
    audioSynth.play(item, gain, spOverride ?? currentSpecies.id, true);
  };

  const openInstallDialog = (tab: "mac" | "win" | "src") => {
    setInstallTab(tab);
    setMobileMenuOpen(false);
    installDialogRef.current?.showModal();
  };

  const copyText = async (key: string, text: string) => {
    try {
      await navigator.clipboard.writeText(text);
      setCopiedKey(key);
      window.setTimeout(
        () => setCopiedKey((k) => (k === key ? null : k)),
        1800,
      );
    } catch {
      // clipboard unavailable
    }
  };

  const cycleHeroCat = () => {
    const nextIdx = (heroIdx + 1) % HERO_CYCLE.length;
    setHeroIdx(nextIdx);
    const snd = HERO_CYCLE[nextIdx]?.sound;
    if (snd) playPageSound(snd);
  };

  const heroClip = HERO_CYCLE[heroIdx]?.clip ?? "idle";

  return (
    <div className="min-h-dvh bg-[#eaeaea] text-[#050505]">
      <a href="#hero-heading" className="skip-link">
        {zh ? "跳至主内容" : "Skip to main content"}
      </a>

      {/* Live Desktop Cursor-Following Cat Companion (like catcursor.space!) */}
      <LiveCursorCat
        enabled={cursorCatEnabled && !reducedMotion}
        speciesId={currentSpecies.id}
        primaryColor={primaryOverride}
        eyeColor={eyeOverride}
        mixer={mixer}
      />

      {/* Top Header */}
      <header className="edge-pad flex h-[76px] items-center justify-between gap-4 pt-3">
        <Link
          href="/"
          className="inline-flex min-h-[44px] items-center rounded-[12px]"
        >
          <TailKittyBrandMark />
        </Link>

        <nav
          aria-label={zh ? "主导航" : "Primary"}
          className="hidden items-center gap-2 md:flex"
        >
          <button
            type="button"
            onClick={() => setCursorCatEnabled((v) => !v)}
            aria-pressed={cursorCatEnabled}
            title={
              zh
                ? "在当前网页开关实时跟鼠猫咪"
                : "Toggle live cursor-following cat on this page"
            }
            className="pill-nav hidden lg:inline-flex"
          >
            <span
              aria-hidden="true"
              className={`h-2.5 w-2.5 rounded-full ${
                cursorCatEnabled ? "bg-[#e9b53a]" : "bg-[#b8b8b3]"
              }`}
            />
            <span>
              {cursorCatEnabled
                ? zh
                  ? "跟鼠中"
                  : "Following"
                : zh
                  ? "已暂停"
                  : "Paused"}
            </span>
          </button>

          <button
            type="button"
            onClick={toggleLocale}
            className="pill-nav"
            aria-label={zh ? "Switch to English" : "切换为中文"}
          >
            <Globe className="h-4 w-4 text-[#4c4c4a]" aria-hidden="true" />
            <span>{zh ? "EN" : "中文"}</span>
          </button>

          <a href="#scene-video" className="pill-nav hidden xl:inline-flex">
            <Play className="h-3.5 w-3.5 fill-current" aria-hidden="true" />
            <span>{zh ? "宣传短片" : "30s Film"}</span>
          </a>

          <a href="#scene-cats" className="pill-nav relative">
            <span>{zh ? "三只猫" : "3 Cats"}</span>
            <span className="absolute -top-2 -right-2 rotate-[8deg] rounded-[10px] bg-[#e9b53a] px-2 text-[12px] font-bold leading-[20px] text-[#050505]">
              {zh ? "15色" : "New"}
            </span>
          </a>

          <Link href="/playground" className="pill-nav">
            {zh ? "互动沙盒" : "Playground"}
          </Link>

          <Link href="/playground#sheet" className="pill-nav">
            {zh ? "骨骼帧表" : "Sprite sheet"}
          </Link>

          <button
            type="button"
            onClick={() => openInstallDialog("mac")}
            className="pill-nav pill-amber"
          >
            {zh ? "免费下载" : "Get app"}
          </button>

          <a
            href={GITHUB_REPO_URL}
            target="_blank"
            rel="noopener noreferrer"
            aria-label="GitHub (zijian567/TailKitty)"
            title="GitHub · zijian567/TailKitty"
            className="pill-nav h-[44px] w-[44px] px-0"
          >
            <GitHubLogo className="h-[19px] w-[19px]" />
          </a>
        </nav>

        {/* Mobile menu trigger (>= 44x44 touch targets) */}
        <div className="flex items-center gap-2 md:hidden">
          <a
            href={GITHUB_REPO_URL}
            target="_blank"
            rel="noopener noreferrer"
            aria-label="GitHub (zijian567/TailKitty)"
            className="pill-nav h-[44px] w-[44px] px-0"
          >
            <GitHubLogo className="h-[19px] w-[19px]" />
          </a>
          <button
            type="button"
            onClick={toggleLocale}
            aria-label={zh ? "Switch to English" : "切换为中文"}
            className="pill-nav h-[44px] px-3.5 text-[14px]"
          >
            {zh ? "EN" : "中文"}
          </button>
          <button
            type="button"
            onClick={() => setMobileMenuOpen((v) => !v)}
            className="pill-nav h-[44px] w-[44px] px-0"
            aria-expanded={mobileMenuOpen}
            aria-label={zh ? "打开菜单" : "Toggle navigation menu"}
          >
            {mobileMenuOpen ? (
              <X className="h-5 w-5" />
            ) : (
              <Menu className="h-5 w-5" />
            )}
          </button>
        </div>
      </header>

      {/* Mobile slide-down nav pills */}
      {mobileMenuOpen && (
        <div className="edge-pad pb-4 md:hidden">
          <div className="flex flex-wrap gap-2 rounded-[22px] bg-[#f6f6f3] p-3">
            <a
              href="#scene-video"
              onClick={() => setMobileMenuOpen(false)}
              className="pill-nav bg-[#eaeaea]"
            >
              {zh ? "30 秒宣传片" : "30s Promo Film"}
            </a>
            <a
              href="#scene-cats"
              onClick={() => setMobileMenuOpen(false)}
              className="pill-nav bg-[#eaeaea]"
            >
              {zh ? "三只猫与配色" : "3 Cats & Swatches"}
            </a>
            <a
              href="#scene-mixer"
              onClick={() => setMobileMenuOpen(false)}
              className="pill-nav bg-[#eaeaea]"
            >
              {zh ? "声音与混音" : "Sound Mixer"}
            </a>
            <Link
              href="/playground"
              onClick={() => setMobileMenuOpen(false)}
              className="pill-nav bg-[#eaeaea]"
            >
              {zh ? "互动沙盒" : "Playground"}
            </Link>
            <Link
              href="/playground#sheet"
              onClick={() => setMobileMenuOpen(false)}
              className="pill-nav bg-[#eaeaea]"
            >
              {zh ? "骨骼帧表" : "Sprite sheet"}
            </Link>
            <button
              type="button"
              onClick={() => openInstallDialog("mac")}
              className="pill-nav pill-amber"
            >
              {zh ? "免费下载" : "Get app"}
            </button>
          </div>
        </div>
      )}

      {/* MAIN HERO */}
      <main>
        <section className="edge-pad pt-3 pb-6 lg:pt-5 lg:pb-8">
          <div className="grid grid-cols-1 items-center gap-8 lg:grid-cols-[minmax(0,540px)_minmax(0,1fr)] lg:gap-12">
            {/* Left Column: H1, Lead, Mobile Above-the-Fold Live Cat, & Signature #f6f6f3 Download Card */}
            <div>
              <h1
                id="hero-heading"
                tabIndex={-1}
                className="hero-h1 text-[#050505] focus:outline-none"
              >
                {zh ? (
                  <>
                    给你的鼠标
                    <br />
                    一点喵格
                  </>
                ) : (
                  <>
                    Give your cursor
                    <br />a purrsonality
                  </>
                )}
              </h1>

              <p className="mt-4 max-w-[46ch] text-[16px] leading-[1.52] text-[#4c4c4a] sm:text-[17px]">
                {zh
                  ? "TailKitty 把一只纯 Rust 白边贴纸猫直接养在系统桌面上。它跟着你的指针漫步飞奔，点击时伸爪拍击，滚轮时团身翻滚，停下来就蜷成一团打盹。"
                  : "TailKitty puts a tiny pure-Rust die-cut cat right beside your desktop cursor. It walks where you point, swats when you click, rolls on scroll, and naps when you stop."}
              </p>

              {/* Mobile-Only Above-the-Fold Interactive Hero Cat (`< lg`) so phone visitors see the cat immediately! */}
              <div className="mt-4 flex flex-col items-center rounded-[24px] bg-[#f6f6f3]/70 py-3 lg:hidden">
                <div className="relative flex w-full max-w-[300px] flex-col items-center justify-center">
                  <div
                    aria-hidden="true"
                    className="absolute bottom-[18%] h-[78px] w-[78%] rounded-[50%] bg-[#e9b53a]"
                  />
                  <button
                    type="button"
                    onClick={cycleHeroCat}
                    className="relative z-10 cursor-pointer rounded-[20px] active:scale-[0.98]"
                    aria-label={
                      zh ? "点一点猫咪切换动作" : "Tap cat to cycle animation"
                    }
                  >
                    <CatCanvas
                      speciesId={currentSpecies.id}
                      primaryColor={primaryOverride}
                      eyeColor={eyeOverride}
                      clip={heroClip}
                      paused={reducedMotion}
                      scale={1.08}
                      width={224}
                      height={184}
                      ariaLabel={
                        zh
                          ? `TailKitty 实时渲染的${currentSpecies.nameZh}`
                          : `TailKitty live ${currentSpecies.nameEn}`
                      }
                    />
                  </button>
                </div>

                <div
                  role="group"
                  aria-label={zh ? "切换展示猫咪" : "Switch hero cat"}
                  className="mt-1 flex items-center gap-2"
                >
                  {SPECIES_CATALOG.map((sp) => {
                    const active = sp.id === speciesId;
                    return (
                      <button
                        key={sp.id}
                        type="button"
                        aria-pressed={active}
                        onClick={() => {
                          setSpeciesId(sp.id);
                          playPageSound("meow", sp.id);
                        }}
                        className={`min-h-[40px] rounded-full px-4 text-[13px] font-bold transition-colors ${
                          active
                            ? "bg-[#050505] text-[#f6f6f3]"
                            : "bg-[#eaeaea] text-[#4c4c4a]"
                        }`}
                      >
                        {zh ? sp.nameZh : sp.nameEn}
                      </button>
                    );
                  })}
                </div>
              </div>

              {/* Signature #f6f6f3 28px Card with tilted tape & swaying feather toy */}
              <div className="relative mt-5 rounded-[28px] bg-[#f6f6f3] p-5 sm:mt-6 sm:p-8">
                <TapeAndToyBadge
                  label={
                    zh ? "TailKitty 2.0 纯 Rust!" : "TailKitty 2.0 is live!"
                  }
                />

                <div className="flex flex-wrap items-end gap-4">
                  <span className="hero-price text-[#050505]">
                    {zh ? "免费" : "Free"}
                  </span>
                  <span className="pb-1 text-[15px] leading-[1.38] text-[#4c4c4a]">
                    {zh ? (
                      <>
                        MIT 开源 · 纯离线运行。
                        <br />
                        macOS 4.75 MB · Windows 822 KB。
                      </>
                    ) : (
                      <>
                        MIT open-source &amp; 100% offline.
                        <br />
                        macOS 4.75 MB · Windows 822 KB.
                      </>
                    )}
                  </span>
                </div>

                {/* 3 Amber Paw Feature Bullets */}
                <ul className="mt-5 space-y-2.5 text-[15px] leading-[1.45] text-[#050505]">
                  <li className="flex items-center gap-3">
                    <AmberPawIcon />
                    <span>
                      {zh
                        ? "漫步、飞奔、拍爪、翻滚、打盹与喵叫"
                        : "Walks, swats, rolls, naps and meows"}
                    </span>
                  </li>
                  <li className="flex items-center gap-3">
                    <AmberPawIcon />
                    <span>
                      {zh
                        ? "黑猫、橘猫与奶牛猫，15 套独立毛色与体型"
                        : "Black, Orange & Cow cats with 15 coat swatches"}
                    </span>
                  </li>
                  <li className="flex items-center gap-3">
                    <AmberPawIcon />
                    <span>
                      {zh
                        ? "离线合成 27 Hz 呼噜音效，随时暂停进入 0 Hz 休眠"
                        : "Offline 27 Hz purr synth, pause to 0 Hz any time"}
                    </span>
                  </li>
                </ul>

                {/* Get it for + 3 black 50px pills */}
                <div className="mt-5">
                  <div className="text-[14px] font-bold text-[#050505]">
                    {zh ? "选择平台获取" : "Get it for"}
                  </div>
                  <div className="mt-2.5 grid grid-cols-3 gap-2 sm:gap-2.5">
                    <button
                      type="button"
                      onClick={() => openInstallDialog("mac")}
                      className="pill-nav pill-ink h-[50px] rounded-[25px] px-2.5 text-[14px] sm:px-3 sm:text-[15px]"
                    >
                      <AppleLogo className="h-4.5 w-4.5 shrink-0" />
                      <span>Mac</span>
                    </button>
                    <button
                      type="button"
                      onClick={() => openInstallDialog("win")}
                      className="pill-nav pill-ink h-[50px] rounded-[25px] px-2.5 text-[14px] sm:px-3 sm:text-[15px]"
                    >
                      <WindowsLogo className="h-4 w-4 shrink-0" />
                      <span>Windows</span>
                    </button>
                    <button
                      type="button"
                      onClick={() => openInstallDialog("src")}
                      className="pill-nav pill-ink h-[50px] rounded-[25px] px-2.5 text-[14px] sm:px-3 sm:text-[15px]"
                    >
                      <Terminal className="h-4 w-4 shrink-0" aria-hidden="true" />
                      <span>{zh ? "源码" : "Source"}</span>
                    </button>
                  </div>
                </div>

                {/* Full-width 52px Amber Pill -> Live Playground */}
                <Link
                  href="/playground"
                  className="pill-nav pill-amber mt-2.5 flex h-[52px] w-full rounded-[26px] text-[15px] sm:text-[16px]"
                >
                  {zh
                    ? "在线打开互动沙盒试玩"
                    : "Try it live in the Playground"}
                </Link>

                {/* High-touch direct download pills */}
                <div className="mt-3.5 flex flex-wrap items-center gap-x-3 gap-y-1.5 text-[13px] text-[#4c4c4a]">
                  <span>{zh ? "直链极速下载：" : "Direct download:"}</span>
                  <a
                    href={downloadHref("TailKitty-macos-universal.dmg")}
                    download="TailKitty-macos-universal.dmg"
                    className="inline-flex min-h-[36px] items-center font-bold text-[#050505] underline decoration-[#050505]/60 underline-offset-3 hover:decoration-[#050505]"
                  >
                    macOS (.dmg · 4.75 MB)
                  </a>
                  <span aria-hidden="true">·</span>
                  <a
                    href={downloadHref("TailKitty-windows-x64.zip")}
                    download="TailKitty-windows-x64.zip"
                    className="inline-flex min-h-[36px] items-center font-bold text-[#050505] underline decoration-[#050505]/60 underline-offset-3 hover:decoration-[#050505]"
                  >
                    Windows (.zip · 822 KB)
                  </a>
                  <span aria-hidden="true">·</span>
                  <button
                    type="button"
                    onClick={() => openInstallDialog("mac")}
                    className="inline-flex min-h-[36px] items-center underline decoration-[#4c4c4a] underline-offset-3 hover:text-[#050505] cursor-pointer"
                  >
                    {zh ? "校验值与安装说明" : "SHA-256 & guide"}
                  </button>
                </div>
              </div>
            </div>

            {/* Right Column (`lg+`): Crisp Desktop-Faithful Real-WASM Cat + Warm Amber Yarn Ball Companion */}
            <div className="hidden flex-col items-center justify-center lg:flex">
              <div className="relative flex w-full max-w-[480px] flex-col items-center justify-center py-2">
                {/* Signature warm amber oval mat (#e9b53a) */}
                <div
                  aria-hidden="true"
                  className="absolute bottom-[23%] h-[126px] w-[82%] max-w-[372px] rounded-[50%] bg-[#e9b53a]"
                />

                <button
                  type="button"
                  onClick={cycleHeroCat}
                  className="relative z-10 cursor-pointer rounded-[28px] transition-transform duration-150 active:scale-[0.98]"
                  aria-label={
                    zh
                      ? "点击切换首页实机猫咪动作"
                      : "Click giant cat to cycle live animation"
                  }
                >
                  <CatCanvas
                    speciesId={currentSpecies.id}
                    primaryColor={primaryOverride}
                    eyeColor={eyeOverride}
                    clip={heroClip}
                    paused={reducedMotion}
                    scale={1.45}
                    width={336}
                    height={276}
                    ariaLabel={
                      zh
                        ? `TailKitty 实时渲染的${currentSpecies.nameZh}`
                        : `TailKitty live ${currentSpecies.nameEn}`
                    }
                  />
                </button>

                {/* Matching Warm Amber Yarn Ball seated right beside the mat edge */}
                <Link
                  href="/playground"
                  title={
                    zh
                      ? "去沙盒拍击毛线球"
                      : "Bat the 3D yarn ball in Playground"
                  }
                  className="absolute right-[10%] bottom-[21%] z-20 transition-transform hover:scale-108"
                >
                  <AmberYarnIcon size={46} />
                </Link>

                {/* Species switcher pills (>= 40px touch height) */}
                <div
                  role="group"
                  aria-label={zh ? "切换首页展示猫咪" : "Switch hero cat species"}
                  className="relative z-10 mt-2 flex items-center gap-2"
                >
                  {SPECIES_CATALOG.map((sp) => {
                    const active = sp.id === speciesId;
                    return (
                      <button
                        key={sp.id}
                        type="button"
                        aria-pressed={active}
                        onClick={() => {
                          setSpeciesId(sp.id);
                          playPageSound("meow", sp.id);
                        }}
                        className={`min-h-[40px] rounded-full px-4 text-[14px] font-bold transition-colors cursor-pointer ${
                          active
                            ? "bg-[#050505] text-[#f6f6f3]"
                            : "bg-[#f6f6f3] text-[#4c4c4a] hover:bg-[#dcdcd9] hover:text-[#050505]"
                        }`}
                      >
                        {zh ? sp.nameZh : sp.nameEn}
                      </button>
                    );
                  })}
                </div>
                <p className="mt-2 text-[13px] text-[#4c4c4a]">
                  {zh
                    ? "移动鼠标体验实时跟随 · 点一点大猫切换动作"
                    : "Move your cursor for live chase · Click the cat to play"}
                </p>
              </div>
            </div>
          </div>

          {/* Compact Scroll Cue seated cleanly with matching warm-amber yarn ball */}
          <div className="mt-4 flex justify-center lg:mt-3">
            <a
              href="#scene-video"
              className="inline-flex min-h-[40px] items-center gap-2 rounded-full border-2 border-[#050505]/85 bg-[#f6f6f3] px-4 py-1 text-[12px] font-bold tracking-[0.03em] text-[#050505] transition-transform hover:translate-y-0.5"
            >
              <AmberYarnIcon size={22} />
              <span>
                {zh ? "观看 30 秒实机宣传片 ↓" : "WATCH 30S PROMO FILM ↓"}
              </span>
            </a>
          </div>
        </section>

        {/* 30-SECOND OFFICIAL PROMO VIDEO THEATER (`#scene-video`) */}
        <section
          id="scene-video"
          className="edge-pad scroll-mt-6 border-t-2 border-[#d4d4d1] py-14 lg:py-20"
        >
          <div className="mx-auto max-w-[1160px]">
            <div className="mx-auto max-w-[760px] text-center">
              <span className="inline-flex items-center gap-2 rounded-full bg-[#f6f6f3] px-3.5 py-1 text-[12px] font-bold text-[#050505] ring-1 ring-[#d4d4d1]">
                <span
                  aria-hidden="true"
                  className="h-2 w-2 rounded-full bg-[#e9b53a]"
                />
                {zh
                  ? "TailKitty 2.0 · 30 秒实机宣传短片"
                  : "TailKitty 2.0 · 30s Official Promo"}
              </span>
              <h2 className="scene-h2 mt-3 text-[#050505]">
                {zh ? (
                  <>
                    30 秒看懂这只
                    <br className="sm:hidden" />
                    纯 Rust 桌面猫
                  </>
                ) : (
                  "Meet your pure-Rust cursor cat in 30 seconds"
                )}
              </h2>
              <p className="mt-3 text-[15px] leading-[1.55] text-[#4c4c4a] sm:text-[17px]">
                {zh
                  ? "从点击唤醒喵叫、拍击 3D 毛线球、15 套毛色声线，到 2.5D 程序化骨骼与 19.6 MB 超轻常驻，一镜到底。"
                  : "From click-triggered meows, 3D yarn physics, and 15 coat voices to 2.5D procedural bones and a 19.6 MB native footprint."}
              </p>
            </div>

            <div className="shot-frame mt-7 overflow-hidden p-2.5 sm:mt-8 sm:p-4">
              {/* Tactile Window Toolbar (keeps 100% of the 16:9 video canvas unobstructed on mobile & desktop!) */}
              <div className="mb-2.5 flex flex-wrap items-center justify-between gap-2 px-1.5 sm:mb-3 sm:px-2">
                <div className="flex items-center gap-2">
                  <span
                    aria-hidden="true"
                    className="flex items-center gap-1.5"
                  >
                    <i className="block h-3 w-3 rounded-full bg-[#ff5f57]" />
                    <i className="block h-3 w-3 rounded-full bg-[#febc2e]" />
                    <i className="block h-3 w-3 rounded-full bg-[#28c840]" />
                  </span>
                  <span className="type-mono ml-1 text-[12px] font-bold text-[#050505] sm:text-[13px]">
                    tailkitty-promo.mp4
                  </span>
                  <span className="type-mono hidden rounded-full bg-[#eaeaea] px-2.5 py-0.5 text-[11px] font-semibold text-[#4c4c4a] sm:inline-block">
                    1080p · 30fps
                  </span>
                </div>

                <div className="flex items-center gap-1.5 sm:gap-2">
                  <button
                    type="button"
                    onClick={togglePromoPlay}
                    aria-label={
                      promoPlaying
                        ? zh
                          ? "暂停宣传片"
                          : "Pause promo video"
                        : zh
                          ? "播放宣传片"
                          : "Play promo video"
                    }
                    className="inline-flex min-h-[40px] items-center gap-1.5 rounded-full bg-[#eaeaea] px-3.5 text-[12px] font-bold text-[#050505] transition-colors hover:bg-[#dcdcd9] cursor-pointer sm:text-[13px]"
                  >
                    {promoPlaying ? (
                      <>
                        <Pause className="h-3.5 w-3.5" aria-hidden="true" />
                        <span>{zh ? "暂停" : "Pause"}</span>
                      </>
                    ) : (
                      <>
                        <Play
                          className="h-3.5 w-3.5 fill-current"
                          aria-hidden="true"
                        />
                        <span>{zh ? "播放" : "Play"}</span>
                      </>
                    )}
                  </button>

                  <button
                    type="button"
                    onClick={togglePromoSound}
                    aria-pressed={!promoMuted}
                    className={`inline-flex min-h-[40px] items-center gap-1.5 rounded-full px-3.5 text-[12px] font-bold transition-colors cursor-pointer sm:px-4 sm:text-[13px] ${
                      promoMuted
                        ? "bg-[#e9b53a] text-[#050505] hover:bg-[#dfa92c]"
                        : "bg-[#050505] text-[#f6f6f3] hover:bg-[#242423]"
                    }`}
                  >
                    {promoMuted ? (
                      <>
                        <VolumeX className="h-3.5 w-3.5" aria-hidden="true" />
                        <span>
                          {zh ? "开启原装猫叫与配乐" : "Unmute cat SFX & music"}
                        </span>
                      </>
                    ) : (
                      <>
                        <Volume2 className="h-3.5 w-3.5" aria-hidden="true" />
                        <span>
                          {zh ? "原装音轨播放中" : "Sound on"}
                        </span>
                      </>
                    )}
                  </button>
                </div>
              </div>

              <video
                ref={promoVideoRef}
                src="/media/tailkitty-promo.mp4"
                poster="/media/tailkitty-promo-poster.png"
                autoPlay={!reducedMotion}
                loop
                muted={promoMuted}
                playsInline
                controls={!promoMuted}
                preload="metadata"
                onPlay={() => setPromoPlaying(true)}
                onPause={() => setPromoPlaying(false)}
                onVolumeChange={(e) => setPromoMuted(e.currentTarget.muted)}
                onClick={() => {
                  if (promoMuted) {
                    togglePromoSound();
                  } else {
                    togglePromoPlay();
                  }
                }}
                aria-label={
                  zh
                    ? "TailKitty v2.0 30 秒实机产品宣传片"
                    : "TailKitty v2.0 30-second product promo video"
                }
                className="block aspect-video w-full cursor-pointer rounded-[18px] border-2 border-[#d4d4d1] bg-[#eaeaea] object-cover sm:rounded-[20px]"
              />
            </div>
          </div>
        </section>

        {/* 4-SCENE ALTERNATING VISUAL TOUR */}
        <div className="border-t-2 border-[#d4d4d1]">
          {/* Scene 1: Visual Left / Copy Right — It reacts to everything you do */}
          <section id="scene-moves" className="edge-pad py-16 lg:py-24">
            <div className="mx-auto grid max-w-[1380px] grid-cols-1 items-center gap-10 lg:grid-cols-[minmax(0,1.15fr)_minmax(0,420px)] lg:gap-16">
              <div className="shot-frame p-5 sm:p-7">
                <div className="mb-4 flex items-center justify-between gap-2">
                  <span className="text-[14px] font-bold text-[#050505]">
                    {zh
                      ? "6 类核心鼠标反馈（点击卡片可试听）"
                      : "6 core cursor reactions (click any tile)"}
                  </span>
                  <span className="rounded-full bg-[#eaeaea] px-3 py-0.5 text-[12px] font-semibold text-[#4c4c4a]">
                    {zh ? "16 段程序化动作" : "16 live animations"}
                  </span>
                </div>
                <div className="grid grid-cols-2 gap-3 sm:grid-cols-3">
                  {SCENE1_MOVES.map((m) => {
                    const selected = activeScene1Clip === m.clip;
                    return (
                      <button
                        key={m.clip}
                        type="button"
                        onClick={() => {
                          setActiveScene1Clip(m.clip);
                          if (m.sound) playPageSound(m.sound);
                        }}
                        className={`flex flex-col items-center rounded-[20px] p-3 transition-colors cursor-pointer ${
                          selected
                            ? "bg-[#e9b53a]/28 ring-2 ring-[#e9b53a]"
                            : "bg-[#eaeaea] hover:bg-[#dcdcd9]"
                        }`}
                      >
                        <CatCanvas
                          speciesId={currentSpecies.id}
                          primaryColor={primaryOverride}
                          eyeColor={eyeOverride}
                          clip={m.clip}
                          paused={reducedMotion}
                          scale={0.68}
                          width={142}
                          height={118}
                          ariaLabel={zh ? m.zh : m.en}
                        />
                        <span className="mt-1 text-[13px] font-bold text-[#050505]">
                          {zh ? m.zh : m.en}
                        </span>
                      </button>
                    );
                  })}
                </div>
              </div>

              <div>
                <h2 className="scene-h2 text-[#050505]">
                  {zh ? (
                    <>
                      你的每一次操作，
                      <br />
                      它都有回应
                    </>
                  ) : (
                    "It reacts to everything you do"
                  )}
                </h2>
                <p className="mt-5 text-[17px] leading-[1.58] text-[#4c4c4a] sm:text-[18px]">
                  {zh
                    ? "鼠标微移时轻快漫步，跨屏移动自动切换飞奔。左键、右键、中键分别触发左爪、右爪和双爪扑击，滚轮滚动团身翻滚，轻晃鼠标开心呼噜冒爱心，猛晃则晕头转向摔倒冒金星，停下来片刻便乖巧端坐、蜷成一团打盹。"
                    : "It walks on gentle moves and breaks into a gallop across screens. Left, right, and middle clicks trigger paw swats; scroll curls it into a ball; gentle wiggles spark purrs and hearts; hard shakes make it spin dizzy; and pausing lets it sit, curl up, and nap."}
                </p>
                <div className="mt-6">
                  <Link href="/playground" className="pill-nav">
                    {zh
                      ? "去互动沙盒亲手试一试 →"
                      : "Try every move in Playground →"}
                  </Link>
                </div>
              </div>
            </div>
          </section>

          {/* Scene 2: Copy Left / Visual Right — Pick your cat and make it yours */}
          <section
            id="scene-cats"
            className="edge-pad scroll-mt-6 border-t-2 border-[#d4d4d1] py-16 lg:py-24"
          >
            <div className="mx-auto grid max-w-[1380px] grid-cols-1 items-center gap-10 lg:grid-cols-[minmax(0,420px)_minmax(0,1.15fr)] lg:gap-16">
              <div className="order-2 lg:order-1">
                <h2 className="scene-h2 text-[#050505]">
                  {zh ? (
                    <>
                      三只猫，
                      <br />
                      15 套配色随心换
                    </>
                  ) : (
                    "Pick your cat and make it yours"
                  )}
                </h2>
                <p className="mt-5 text-[17px] leading-[1.58] text-[#4c4c4a] sm:text-[18px]">
                  {zh
                    ? "内置黑猫、橘猫（额头 M 纹、背脊虎斑与环纹尾、温厚低音）与奶牛猫（黑白花斑、白围兜与四只白袜、活泼高音）。在菜单栏或系统托盘中随时无感切换，每只猫独立记忆自己的毛色、眼色、体型与角色音量。"
                    : "Switch seamlessly between Black Cat, Orange Tabby (stripes, ringed tail, deeper voice), and Cow Cat (piebald patches, white bib & socks, brighter meow). Every cat keeps its own coat, eyes, size, and voice profile."}
                </p>
                <div className="mt-5 rounded-[20px] bg-[#f6f6f3] p-4 text-[14px] leading-[1.55] text-[#4c4c4a]">
                  <span className="font-bold text-[#050505]">
                    {zh ? "当前选中：" : "Selected: "}
                  </span>
                  {zh
                    ? `${currentSpecies.nameZh} · ${currentSwatch.nameZh}（${currentSpecies.voiceDescZh}）`
                    : `${currentSpecies.nameEn} · ${currentSwatch.nameEn} (${currentSpecies.voiceDescEn})`}
                </div>
              </div>

              <div className="shot-frame order-1 p-5 sm:p-7 lg:order-2">
                <div className="grid grid-cols-3 gap-2.5">
                  {SPECIES_CATALOG.map((sp) => {
                    const selected = sp.id === speciesId;
                    const sw =
                      sp.swatches.find(
                        (item) => item.id === swatchBySpecies[sp.id],
                      ) ?? sp.swatches[0];
                    const pOv = sw.id.endsWith("-default") ? null : sw.primary;
                    const eOv = sw.id.endsWith("-default") ? null : sw.eye;
                    return (
                      <button
                        key={sp.id}
                        type="button"
                        onClick={() => {
                          setSpeciesId(sp.id);
                          playPageSound("meow", sp.id);
                        }}
                        className={`flex flex-col items-center rounded-[20px] p-2.5 transition-all cursor-pointer sm:p-3 ${
                          selected
                            ? "bg-[#e9b53a]/24 ring-[2.5px] ring-[#e9b53a]"
                            : "bg-[#eaeaea] hover:bg-[#dcdcd9]"
                        }`}
                      >
                        <CatCanvas
                          speciesId={sp.id}
                          primaryColor={pOv}
                          eyeColor={eOv}
                          clip={selected ? "walk" : "idle"}
                          paused={reducedMotion}
                          scale={0.68}
                          width={144}
                          height={122}
                          ariaLabel={zh ? sp.nameZh : sp.nameEn}
                        />
                        <span className="mt-1 text-[14px] font-bold text-[#050505]">
                          {zh ? sp.nameZh : sp.nameEn}
                        </span>
                        <span className="type-mono text-[11px] text-[#4c4c4a]">
                          {sp.vocalPitchFactor.toFixed(2)}×
                        </span>
                      </button>
                    );
                  })}
                </div>

                {/* 5 Authentic Swatches for Current Cat (desktop circular style on mobile, zero orphan wrapping!) */}
                <div className="mt-5 rounded-[20px] bg-[#eaeaea] p-4">
                  <div className="mb-3 flex flex-wrap items-center justify-between gap-2 text-[13px]">
                    <span className="font-bold text-[#050505]">
                      {zh
                        ? `${currentSpecies.nameZh}配色 · ${currentSwatch.nameZh}`
                        : `${currentSpecies.nameEn} · ${currentSwatch.nameEn}`}
                    </span>
                    <span className="type-mono text-[12px] text-[#4c4c4a]">
                      {currentSwatch.primary} · {currentSwatch.eye}
                    </span>
                  </div>
                  <div className="grid grid-cols-5 gap-1.5 sm:gap-2">
                    {currentSpecies.swatches.map((sw) => {
                      const active = sw.id === currentSwatch.id;
                      const swLabel = zh ? sw.nameZh : sw.nameEn;
                      return (
                        <button
                          key={sw.id}
                          type="button"
                          aria-pressed={active}
                          aria-label={swLabel}
                          title={swLabel}
                          onClick={() =>
                            setSwatchBySpecies((prev) => ({
                              ...prev,
                              [currentSpecies.id]: sw.id,
                            }))
                          }
                          className={`flex min-h-[52px] flex-col items-center justify-center gap-1.5 rounded-[14px] px-1 py-2 transition-colors cursor-pointer sm:min-h-[68px] ${
                            active
                              ? "bg-[#f6f6f3] ring-2 ring-[#e9b53a]"
                              : "hover:bg-[#dcdcd9]"
                          }`}
                        >
                          <span
                            className="relative flex h-9 w-9 shrink-0 items-center justify-center rounded-full border-2 border-[#f6f6f3] shadow-xs"
                            style={{ backgroundColor: sw.primary }}
                          >
                            <span
                              className="h-3.5 w-3.5 rounded-full border border-white/80"
                              style={{ backgroundColor: sw.eye }}
                            />
                            {active && (
                              <span className="absolute -right-1 -bottom-1 flex h-4 w-4 items-center justify-center rounded-full bg-[#050505] text-[#f6f6f3]">
                                <Check className="h-2.5 w-2.5" />
                              </span>
                            )}
                          </span>
                          <span className="hidden text-center text-[11px] font-bold leading-tight whitespace-nowrap text-[#050505] sm:block">
                            {swLabel}
                          </span>
                        </button>
                      );
                    })}
                  </div>
                </div>
              </div>
            </div>
          </section>

          {/* Scene 3 (`#scene-mixer`): Visual Left / Copy Right — Loud, quiet, or paused */}
          <section
            id="scene-mixer"
            className="edge-pad scroll-mt-6 border-t-2 border-[#d4d4d1] py-16 lg:py-24"
          >
            <div className="mx-auto grid max-w-[1380px] grid-cols-1 items-center gap-10 lg:grid-cols-[minmax(0,1.15fr)_minmax(0,420px)] lg:gap-16">
              <div className="shot-frame space-y-4 p-5 sm:p-7">
                <div className="flex items-center justify-between gap-3">
                  <div className="flex items-center gap-2.5">
                    {mixer.masterEnabled && mixer.masterVolume > 0 ? (
                      <Volume2
                        className="h-5 w-5 text-[#050505]"
                        aria-hidden="true"
                      />
                    ) : (
                      <VolumeX
                        className="h-5 w-5 text-[#4c4c4a]"
                        aria-hidden="true"
                      />
                    )}
                    <span className="text-[16px] font-bold text-[#050505]">
                      {zh ? "声音与三级独立音量" : "Sound & 3-Tier Volume"}
                    </span>
                  </div>
                  <div className="flex items-center gap-2.5">
                    <span className="type-mono text-[13px] font-semibold text-[#050505]">
                      {mixer.masterEnabled ? `${mixer.masterVolume}%` : zh ? "已静音" : "Muted"}
                    </span>
                    <Switch
                      checked={mixer.masterEnabled}
                      onCheckedChange={(v) => {
                        if (!v) audioSynth.stopActive();
                        setMixer((p) => ({ ...p, masterEnabled: v }));
                      }}
                      aria-label={zh ? "声音总开关" : "Master sound switch"}
                    />
                  </div>
                </div>

                {/* Master + 2 Group Switches & Sliders (full-width 2-row sliders on mobile, 3-col inline on sm+) */}
                <div className="space-y-3.5 rounded-[20px] bg-[#eaeaea] p-4 sm:space-y-2.5">
                  <div className="space-y-2 text-[13px] sm:grid sm:grid-cols-[144px_1fr_44px] sm:items-center sm:gap-3 sm:space-y-0">
                    <div className="flex items-center justify-between">
                      <span className="font-bold text-[#050505]">
                        {zh ? "总音量" : "Master"}
                      </span>
                      <span className="type-mono text-[#4c4c4a] sm:hidden">
                        {mixer.masterEnabled ? `${mixer.masterVolume}%` : "0%"}
                      </span>
                    </div>
                    <Slider
                      aria-label={zh ? "总音量" : "Master volume"}
                      min={0}
                      max={100}
                      step={1}
                      disabled={!mixer.masterEnabled}
                      value={[mixer.masterVolume]}
                      onValueChange={([v]) =>
                        setMixer((p) => ({ ...p, masterVolume: v }))
                      }
                    />
                    <span className="type-mono hidden text-right text-[#4c4c4a] sm:block">
                      {mixer.masterEnabled ? `${mixer.masterVolume}%` : "0%"}
                    </span>
                  </div>

                  <div className="space-y-2 text-[13px] sm:grid sm:grid-cols-[144px_1fr_44px] sm:items-center sm:gap-3 sm:space-y-0">
                    <div className="flex items-center justify-between">
                      <div className="flex items-center gap-2">
                        <Switch
                          checked={mixer.actionGroupEnabled}
                          disabled={!mixer.masterEnabled}
                          onCheckedChange={(v) =>
                            setMixer((p) => ({ ...p, actionGroupEnabled: v }))
                          }
                          aria-label={zh ? "操作音效开关" : "Action SFX toggle"}
                        />
                        <span className="font-bold text-[#050505]">
                          {zh ? "操作音效" : "Actions"}
                        </span>
                      </div>
                      <span className="type-mono text-[#4c4c4a] sm:hidden">
                        {mixer.masterEnabled && mixer.actionGroupEnabled
                          ? `${mixer.actionGroupVolume}%`
                          : "0%"}
                      </span>
                    </div>
                    <Slider
                      aria-label={zh ? "操作音效音量" : "Action SFX volume"}
                      min={0}
                      max={100}
                      step={1}
                      disabled={!mixer.masterEnabled || !mixer.actionGroupEnabled}
                      value={[mixer.actionGroupVolume]}
                      onValueChange={([v]) =>
                        setMixer((p) => ({ ...p, actionGroupVolume: v }))
                      }
                    />
                    <span className="type-mono hidden text-right text-[#4c4c4a] sm:block">
                      {mixer.masterEnabled && mixer.actionGroupEnabled
                        ? `${mixer.actionGroupVolume}%`
                        : "0%"}
                    </span>
                  </div>

                  <div className="space-y-2 text-[13px] sm:grid sm:grid-cols-[144px_1fr_44px] sm:items-center sm:gap-3 sm:space-y-0">
                    <div className="flex items-center justify-between">
                      <div className="flex items-center gap-2">
                        <Switch
                          checked={mixer.speciesGroupEnabled}
                          disabled={!mixer.masterEnabled}
                          onCheckedChange={(v) =>
                            setMixer((p) => ({ ...p, speciesGroupEnabled: v }))
                          }
                          aria-label={zh ? "猫咪声音开关" : "Cat voice toggle"}
                        />
                        <span className="truncate font-bold text-[#050505]">
                          {zh ? `${currentSpecies.nameZh}声` : "Cat voice"}
                        </span>
                      </div>
                      <span className="type-mono text-[#4c4c4a] sm:hidden">
                        {mixer.masterEnabled && mixer.speciesGroupEnabled
                          ? `${mixer.speciesGroupVolume}%`
                          : "0%"}
                      </span>
                    </div>
                    <Slider
                      aria-label={zh ? "猫咪声音音量" : "Cat voice volume"}
                      min={0}
                      max={100}
                      step={1}
                      disabled={
                        !mixer.masterEnabled || !mixer.speciesGroupEnabled
                      }
                      value={[mixer.speciesGroupVolume]}
                      onValueChange={([v]) =>
                        setMixer((p) => ({ ...p, speciesGroupVolume: v }))
                      }
                    />
                    <span className="type-mono hidden text-right text-[#4c4c4a] sm:block">
                      {mixer.masterEnabled && mixer.speciesGroupEnabled
                        ? `${mixer.speciesGroupVolume}%`
                        : "0%"}
                    </span>
                  </div>
                </div>

                {/* 6 Real Offline Synth Audition Pills (>= 44px touch height, respects master & group switches!) */}
                <div className="grid grid-cols-2 gap-2 sm:grid-cols-3">
                  {SOUND_SAMPLES.map((s) => {
                    const eff = Math.round(
                      computeEffectiveVolume(mixer, s.id, false) * 100,
                    );
                    return (
                      <button
                        key={s.id}
                        type="button"
                        disabled={eff === 0}
                        onClick={() => playPageSound(s.id)}
                        className="flex min-h-[44px] items-center justify-between rounded-[16px] bg-[#eaeaea] px-3.5 py-2.5 text-left transition-colors hover:bg-[#e9b53a] disabled:cursor-not-allowed disabled:opacity-45 cursor-pointer"
                      >
                        <span className="inline-flex items-center gap-1.5 text-[13px] font-bold text-[#050505]">
                          <Play
                            className="h-3.5 w-3.5 fill-current"
                            aria-hidden="true"
                          />
                          {zh ? s.zh : s.en}
                        </span>
                        <span className="type-mono text-[11px] text-[#4c4c4a]">
                          {eff}%
                        </span>
                      </button>
                    );
                  })}
                </div>
              </div>

              <div>
                <h2 className="scene-h2 text-[#050505]">
                  {zh ? (
                    <>
                      响亮、轻柔，
                      <br />
                      或随时一键安静
                    </>
                  ) : (
                    "Loud, quiet, or paused"
                  )}
                </h2>
                <p className="mt-5 text-[17px] leading-[1.58] text-[#4c4c4a] sm:text-[18px]">
                  {zh
                    ? "零外部录音文件，所有 27 Hz 胸腔呼噜、随角色变调的猫叫与拍爪声均由本地合成器实时生成。总音量 × 分组音量 × 单项音量支持按 1% 精细调节，静音 3 秒自动释放声卡，开会或专注时可随时快捷键一键休眠。"
                    : "Zero audio files bundled — every 27 Hz purr, pitched meow, paw tap, and roll is synthesized live offline. Fine-tune 3 volume tiers in 1% steps, auto-release audio after 3s of silence, or pause anytime with a shortcut."}
                </p>
                <div className="mt-5 flex flex-wrap gap-2">
                  {SHORTCUTS.map((sc) => (
                    <span
                      key={sc.keys}
                      title={zh ? sc.zh : sc.en}
                      className="type-mono rounded-full bg-[#f6f6f3] px-3 py-1.5 text-[12px] font-semibold text-[#050505]"
                    >
                      {sc.keys}
                    </span>
                  ))}
                </div>
              </div>
            </div>
          </section>

          {/* Scene 4: Copy Left / Visual Right — Pure Rust Native & Featherweight */}
          <section
            id="scene-rust"
            className="edge-pad border-t-2 border-[#d4d4d1] py-16 lg:py-24"
          >
            <div className="mx-auto grid max-w-[1380px] grid-cols-1 items-center gap-10 lg:grid-cols-[minmax(0,420px)_minmax(0,1.15fr)] lg:gap-16">
              <div className="order-2 lg:order-1">
                <h2 className="scene-h2 text-[#050505]">
                  {zh ? (
                    <>
                      纯 Rust 原生打造，
                      <br />
                      轻到几乎感觉不到
                    </>
                  ) : (
                    "Pure Rust native, light as a feather"
                  )}
                </h2>
                <p className="mt-5 text-[17px] leading-[1.58] text-[#4c4c4a] sm:text-[18px]">
                  {zh
                    ? "告别动辄占用数百 MB 内存的 Electron 与网页套壳工具。TailKitty 直接调用 macOS 与 Windows 原生分层透明窗口绘制，单帧矢量渲染仅需 0.36 毫秒，动画循环零垃圾回收卡顿，全天候安静陪伴不抢电。"
                    : "Say goodbye to 300 MB+ Electron and WebView wrappers. TailKitty renders directly to native macOS and Windows click-through windows in 0.36 ms per frame with zero garbage-collection stutter and minimal battery draw."}
                </p>
                <div className="mt-6">
                  <Link href="/playground#sheet" className="pill-nav">
                    {zh
                      ? "打开 16 段骨骼帧表检视器 →"
                      : "Inspect 16 animations & rig →"}
                  </Link>
                </div>
              </div>

              <div className="shot-frame order-1 overflow-hidden p-5 sm:p-6 lg:order-2">
                <div className="mb-3 flex flex-wrap items-center justify-between gap-2">
                  <span className="text-[14px] font-bold text-[#050505]">
                    {zh
                      ? "传统网页套壳桌宠 vs. TailKitty 纯 Rust 原生"
                      : "WebView Desktop Pets vs. TailKitty Pure Rust"}
                  </span>
                  <span className="rounded-full bg-[#e9b53a] px-3 py-0.5 text-[12px] font-bold text-[#050505]">
                    {zh ? "Apple Silicon 120 Hz 实测" : "120 Hz Retina Measured"}
                  </span>
                </div>
                {/* Mobile (< sm): Clean stacked comparison cards (zero crushed 3-line vertical cells!) */}
                <div className="space-y-2 sm:hidden">
                  {BENCHMARK_ROWS.map((row) => (
                    <div
                      key={row.dimensionEn}
                      className="rounded-[16px] bg-[#eaeaea] px-3.5 py-2.5 text-[13px]"
                    >
                      <div className="font-bold text-[#050505]">
                        {zh ? row.dimensionZh : row.dimensionEn}
                      </div>
                      <div className="mt-1.5 flex items-center justify-between gap-2 text-[12px]">
                        <span className="type-mono text-[#4c4c4a] line-through decoration-[#4c4c4a]/50">
                          {zh ? row.v1ValueZh : row.v1ValueEn}
                        </span>
                        <span className="type-mono rounded-full bg-[#f6f6f3] px-2.5 py-0.5 font-bold text-[#050505]">
                          {zh ? row.v2ValueZh : row.v2ValueEn}
                        </span>
                      </div>
                    </div>
                  ))}
                </div>

                {/* Tablet & Desktop (sm+): Full 3-column benchmark table */}
                <div className="hidden overflow-x-auto sm:block">
                  <table className="w-full border-collapse text-left text-[13px]">
                    <caption className="sr-only">
                      {zh
                        ? "传统网页套壳与 TailKitty 纯 Rust 性能对比"
                        : "WebView vs TailKitty Pure Rust comparison"}
                    </caption>
                    <thead>
                      <tr className="border-b border-[#d4d4d1] text-[#4c4c4a]">
                        <th scope="col" className="py-2 pr-3 font-bold">
                          {zh ? "体验维度" : "Metric"}
                        </th>
                        <th scope="col" className="py-2 pr-3 font-bold">
                          {zh ? "传统网页套壳" : "WebView App"}
                        </th>
                        <th
                          scope="col"
                          className="py-2 font-bold text-[#050505]"
                        >
                          TailKitty v2
                        </th>
                      </tr>
                    </thead>
                    <tbody className="divide-y divide-[#d4d4d1]/70">
                      {BENCHMARK_ROWS.map((row) => (
                        <tr key={row.dimensionEn}>
                          <th
                            scope="row"
                            className="py-2.5 pr-3 font-semibold text-[#050505]"
                          >
                            {zh ? row.dimensionZh : row.dimensionEn}
                          </th>
                          <td className="type-mono py-2.5 pr-3 text-[#4c4c4a]">
                            {zh ? row.v1ValueZh : row.v1ValueEn}
                          </td>
                          <td className="type-mono py-2.5 font-bold text-[#050505]">
                            {zh ? row.v2ValueZh : row.v2ValueEn}
                          </td>
                        </tr>
                      ))}
                    </tbody>
                  </table>
                </div>
              </div>
            </div>
          </section>
        </div>

        {/* 3-COLUMN FAQ GRID */}
        <section
          aria-labelledby="faq-heading"
          className="edge-pad border-t-2 border-[#d4d4d1] py-16 lg:py-20"
        >
          <h2 id="faq-heading" className="sr-only">
            {zh ? "常见问题" : "Frequently Asked Questions"}
          </h2>
          <div className="mx-auto grid max-w-[1620px] grid-cols-1 gap-x-12 gap-y-10 md:grid-cols-2 xl:grid-cols-3">
            {FAQ_ITEMS.map((item) => (
              <div key={item.qEn}>
                <h3 className="text-[22px] font-bold leading-[1.24] tracking-[-0.015em] text-[#050505]">
                  {zh ? item.qZh : item.qEn}
                </h3>
                <p className="mt-3 text-[16px] leading-[1.55] text-[#4c4c4a] sm:text-[17px]">
                  {zh ? item.aZh : item.aEn}
                </p>
              </div>
            ))}
          </div>
        </section>

        {/* CONCLUDING BOTTOM DOWNLOAD & PLAYGROUND CTA */}
        <section className="edge-pad border-t-2 border-[#d4d4d1] py-14 lg:py-18">
          <div className="mx-auto flex max-w-[1160px] flex-col items-center justify-between gap-8 rounded-[28px] bg-[#f6f6f3] p-6 text-center sm:p-10 lg:flex-row lg:text-left">
            <div className="flex flex-col items-center gap-5 sm:flex-row">
              <div className="relative flex h-[116px] w-[124px] shrink-0 items-center justify-center rounded-[22px] bg-[#eaeaea]">
                <CatCanvas
                  speciesId={currentSpecies.id}
                  primaryColor={primaryOverride}
                  eyeColor={eyeOverride}
                  clip="purr-and-turn"
                  paused={reducedMotion}
                  scale={0.66}
                  width={120}
                  height={108}
                  ariaLabel={zh ? "开心呼噜的猫咪" : "Happy purring cat"}
                />
              </div>
              <div>
                <h2 className="text-[26px] font-bold leading-[1.18] tracking-[-0.025em] text-[#050505] sm:text-[32px]">
                  {zh ? (
                    <>
                      现在就在桌面上
                      <br className="sm:hidden" />
                      领养一只吧
                    </>
                  ) : (
                    "Bring a cat to your cursor today"
                  )}
                </h2>
                <p className="mt-2 max-w-[46ch] text-[15px] leading-[1.5] text-[#4c4c4a] sm:text-[16px]">
                  {zh
                    ? "MIT 免费开源 · 纯离线无打扰 · 支持 macOS 与 Windows 10/11。"
                    : "Free & MIT open-source · 100% offline · Native for macOS & Windows 10/11."}
                </p>
              </div>
            </div>

            <div className="flex w-full flex-wrap items-center justify-center gap-2.5 lg:w-auto lg:justify-end">
              <button
                type="button"
                onClick={() => openInstallDialog("mac")}
                className="pill-nav pill-ink h-[48px] px-5"
              >
                <AppleLogo className="h-4.5 w-4.5" />
                <span>{zh ? "下载 macOS 版" : "Download for Mac"}</span>
              </button>
              <button
                type="button"
                onClick={() => openInstallDialog("win")}
                className="pill-nav pill-ink h-[48px] px-5"
              >
                <WindowsLogo className="h-4 w-4" />
                <span>{zh ? "下载 Windows 版" : "Download for Windows"}</span>
              </button>
              <Link
                href="/playground"
                className="pill-nav pill-amber h-[48px] px-5"
              >
                {zh ? "打开在线沙盒 →" : "Open Playground →"}
              </Link>
            </div>
          </div>
        </section>
      </main>

      {/* Clean Footer (>= 44px touch height links, zero internal Bundle ID jargon) */}
      <footer className="edge-pad border-t-2 border-[#d4d4d1] py-6 text-[14px] text-[#4c4c4a]">
        <div className="flex flex-wrap items-center justify-between gap-4">
          <span>
            TailKitty v2.0.0 ·{" "}
            {zh ? (
              <>
                纯 Rust 开源桌面鼠标宠物 ·{" "}
                <span className="whitespace-nowrap">MIT 协议</span>
              </>
            ) : (
              "Pure Rust Desktop Companion · MIT License"
            )}
          </span>
          <div className="flex flex-wrap items-center gap-2 sm:gap-4">
            <Link
              href="/playground"
              className="inline-flex min-h-[44px] items-center px-2 hover:text-[#050505]"
            >
              {zh ? "互动沙盒" : "Playground"}
            </Link>
            <Link
              href="/playground#sheet"
              className="inline-flex min-h-[44px] items-center px-2 hover:text-[#050505]"
            >
              {zh ? "骨骼帧表" : "Sprite sheet"}
            </Link>
            <a
              href={GITHUB_REPO_URL}
              target="_blank"
              rel="noopener noreferrer"
              className="inline-flex min-h-[44px] items-center px-2 hover:text-[#050505]"
            >
              GitHub
            </a>
            <button
              type="button"
              onClick={() => openInstallDialog("mac")}
              className="inline-flex min-h-[44px] items-center px-2 hover:text-[#050505] cursor-pointer"
            >
              {zh ? "安装与 SHA-256" : "Install & SHA-256"}
            </button>
          </div>
        </div>
      </footer>

      {/* Native <dialog> Install, SHA-256 & Source Build Sheet — Mobile-Safe Zero Overflow */}
      <dialog
        ref={installDialogRef}
        aria-labelledby="install-dialog-title"
        onClick={(e) => {
          if (e.target === installDialogRef.current) {
            installDialogRef.current?.close();
          }
        }}
        className="m-auto max-h-[88dvh] w-[calc(100%-24px)] max-w-[620px] overflow-y-auto rounded-[28px] bg-[#f6f6f3] p-0 text-[#050505] shadow-[0_24px_60px_rgba(0,0,0,0.24)] backdrop:bg-black/35 backdrop:backdrop-blur-xs sm:w-[calc(100%-32px)]"
      >
        <div className="p-5 sm:p-8">
          <div className="flex items-start justify-between gap-3">
            <div>
              <h2
                id="install-dialog-title"
                className="text-[23px] font-bold tracking-[-0.025em] text-[#050505] sm:text-[26px]"
              >
                {zh ? "下载 TailKitty v2.0" : "Download TailKitty v2.0"}
              </h2>
              <p className="mt-1 text-[13px] leading-[1.5] text-[#4c4c4a] sm:text-[14px]">
                {zh
                  ? "纯离线原生安装包 · 本站直链极速下载 · "
                  : "Offline native installers · High-speed direct download · "}
                <a
                  href={GITHUB_RELEASES_URL}
                  target="_blank"
                  rel="noopener noreferrer"
                  className="font-semibold whitespace-nowrap text-[#050505] underline decoration-[#050505]/50 underline-offset-3 hover:decoration-[#050505]"
                >
                  GitHub Releases ↗
                </a>
              </p>
            </div>
            <button
              type="button"
              onClick={() => installDialogRef.current?.close()}
              aria-label={zh ? "关闭弹窗" : "Close dialog"}
              className="flex h-[44px] w-[44px] shrink-0 items-center justify-center rounded-full bg-[#eaeaea] text-[#050505] hover:bg-[#dcdcd9] cursor-pointer"
            >
              <X className="h-5 w-5" />
            </button>
          </div>

          {/* Platform selector pills (single balanced 3-col row on mobile, flex row on sm+) */}
          <div className="mt-4 grid grid-cols-3 gap-1.5 sm:flex sm:flex-wrap sm:gap-2">
            {(
              [
                {
                  id: "mac",
                  shortLabel: "macOS",
                  label: "macOS Universal",
                },
                {
                  id: "win",
                  shortLabel: "Windows",
                  label: "Windows x64",
                },
                {
                  id: "src",
                  shortLabel: zh ? "源码构建" : "Source",
                  label: zh ? "Rust 源码构建" : "Build from source",
                },
              ] as const
            ).map((t) => (
              <button
                key={t.id}
                type="button"
                onClick={() => setInstallTab(t.id)}
                className={`pill-nav h-[44px] px-2.5 text-[13px] sm:px-4 sm:text-[14px] ${
                  installTab === t.id ? "pill-amber" : "bg-[#eaeaea]"
                }`}
              >
                <span className="sm:hidden">{t.shortLabel}</span>
                <span className="hidden sm:inline">{t.label}</span>
              </button>
            ))}
          </div>

          <div className="mt-4 space-y-4">
            {installTab === "mac" && (
              <div className="space-y-3.5 rounded-[20px] bg-[#eaeaea] p-4 text-[14px] text-[#4c4c4a]">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <span className="font-bold text-[#050505]">
                    TailKitty-macos-universal.dmg
                  </span>
                  <span className="type-mono text-[12px]">
                    4.75 MB · Apple Silicon + Intel
                  </span>
                </div>

                {/* Mobile-safe wrapping download buttons (never bleeds text on 320-390px!) */}
                <div className="space-y-2 pt-0.5">
                  <a
                    href={downloadHref("TailKitty-macos-universal.dmg")}
                    download="TailKitty-macos-universal.dmg"
                    className="pill-nav pill-ink flex h-auto min-h-[50px] w-full items-center justify-center gap-2 rounded-[25px] px-4 py-2.5 text-center text-[14px] leading-snug whitespace-normal sm:text-[15px]"
                  >
                    <Download className="h-4 w-4 shrink-0" aria-hidden="true" />
                    <span>
                      {zh ? (
                        <>
                          下载 macOS 通用包{" "}
                          <span className="whitespace-nowrap">
                            (.dmg · 4.75 MB)
                          </span>
                        </>
                      ) : (
                        <>
                          Download macOS Universal{" "}
                          <span className="whitespace-nowrap">
                            (.dmg · 4.75 MB)
                          </span>
                        </>
                      )}
                    </span>
                  </a>

                  <div className="grid grid-cols-1 gap-2 sm:grid-cols-2">
                    <a
                      href={downloadHref("TailKitty-macos-universal.zip")}
                      download="TailKitty-macos-universal.zip"
                      className="inline-flex min-h-[44px] items-center justify-center gap-1.5 rounded-full bg-[#f6f6f3] px-3.5 py-2 text-center text-[13px] font-bold text-[#050505] transition-colors hover:bg-[#dcdcd9]"
                    >
                      <Download
                        className="h-3.5 w-3.5 shrink-0"
                        aria-hidden="true"
                      />
                      <span>
                        {zh
                          ? "下载 .zip 免挂载包 (3.41 MB)"
                          : "Download .zip bundle (3.41 MB)"}
                      </span>
                    </a>
                    <a
                      href={downloadHref("TailKitty-macos-universal.sha256")}
                      download="TailKitty-macos-universal.sha256"
                      className="inline-flex min-h-[44px] items-center justify-center gap-1.5 rounded-full bg-[#f6f6f3] px-3.5 py-2 text-center text-[13px] font-bold text-[#050505] transition-colors hover:bg-[#dcdcd9]"
                    >
                      <Download
                        className="h-3.5 w-3.5 shrink-0"
                        aria-hidden="true"
                      />
                      <span>
                        {zh ? "下载 .sha256 校验文件" : "Download .sha256 file"}
                      </span>
                    </a>
                  </div>
                </div>

                <ol className="list-decimal space-y-1.5 pl-5 leading-[1.5]">
                  <li>
                    {zh
                      ? "下载并打开 DMG，将左侧「TailKitty」拖入右侧 Applications 文件夹（或按 ⌘C → ⇧⌘A → ⌘V 快捷粘贴）。"
                      : "Download and open the DMG, then drag TailKitty into Applications (or press ⌘C, then ⇧⌘A, then ⌘V)."}
                  </li>
                  <li>
                    {zh
                      ? "推出磁盘映像后从「应用程序」启动，点击顶部菜单栏猫头图标即可切猫、调音量与打开偏好设置。"
                      : "Eject the disk image, launch TailKitty, and click the menu bar cat icon for species & settings."}
                  </li>
                  <li>
                    {zh ? (
                      <>
                        开源社区构建采用本地签名，首次启动若提示无法验证开发者，可在「系统设置 → 隐私与安全性」点击「仍要打开」，或在终端执行：
                        <code className="type-mono mt-1.5 block overflow-x-auto rounded-[10px] bg-[#f6f6f3] px-2.5 py-1.5 text-[12px] whitespace-nowrap text-[#050505]">
                          xattr -cr /Applications/TailKitty.app
                        </code>
                      </>
                    ) : (
                      <>
                        If macOS Gatekeeper prompts on first launch, click
                        &ldquo;Open Anyway&rdquo; in Privacy &amp; Security or
                        run:
                        <code className="type-mono mt-1.5 block overflow-x-auto rounded-[10px] bg-[#f6f6f3] px-2.5 py-1.5 text-[12px] whitespace-nowrap text-[#050505]">
                          xattr -cr /Applications/TailKitty.app
                        </code>
                      </>
                    )}
                  </li>
                </ol>

                <div className="pt-1">
                  <div className="mb-1.5 flex items-center justify-between gap-2">
                    <span className="text-[12px] font-bold text-[#050505]">
                      SHA-256 (macOS)
                    </span>
                    <button
                      type="button"
                      onClick={() => copyText("sha", SHA256_CHECKSUMS)}
                      className="inline-flex min-h-[36px] items-center gap-1 rounded-full bg-[#f6f6f3] px-3 py-1 text-[12px] font-bold text-[#050505] hover:bg-[#dcdcd9] cursor-pointer"
                    >
                      {copiedKey === "sha" ? (
                        <>
                          <Check className="h-3.5 w-3.5" />
                          {zh ? "已复制" : "Copied"}
                        </>
                      ) : (
                        <>
                          <Copy className="h-3.5 w-3.5" />
                          {zh ? "复制" : "Copy"}
                        </>
                      )}
                    </button>
                  </div>
                  <pre className="type-mono overflow-x-auto rounded-[12px] bg-[#f6f6f3] p-3 text-[11px] leading-[1.55] break-all whitespace-pre-wrap text-[#4c4c4a]">
                    <code>{SHA256_CHECKSUMS}</code>
                  </pre>
                </div>
              </div>
            )}

            {installTab === "win" && (
              <div className="space-y-3.5 rounded-[20px] bg-[#eaeaea] p-4 text-[14px] text-[#4c4c4a]">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <span className="font-bold text-[#050505]">
                    TailKitty-windows-x64.zip
                  </span>
                  <span className="type-mono text-[12px]">
                    822 KB · Windows 10 / 11 x64
                  </span>
                </div>

                <div className="space-y-2 pt-0.5">
                  <a
                    href={downloadHref("TailKitty-windows-x64.zip")}
                    download="TailKitty-windows-x64.zip"
                    className="pill-nav pill-ink flex h-auto min-h-[50px] w-full items-center justify-center gap-2 rounded-[25px] px-4 py-2.5 text-center text-[14px] leading-snug whitespace-normal sm:text-[15px]"
                  >
                    <Download className="h-4 w-4 shrink-0" aria-hidden="true" />
                    <span>
                      {zh ? (
                        <>
                          下载 Windows 10/11 包{" "}
                          <span className="whitespace-nowrap">
                            (.zip · 822 KB)
                          </span>
                        </>
                      ) : (
                        <>
                          Download Windows 10/11{" "}
                          <span className="whitespace-nowrap">
                            (.zip · 822 KB)
                          </span>
                        </>
                      )}
                    </span>
                  </a>

                  <div className="grid grid-cols-1 gap-2 sm:grid-cols-2">
                    <a
                      href={downloadHref("TailKitty.exe")}
                      download="TailKitty.exe"
                      className="inline-flex min-h-[44px] items-center justify-center gap-1.5 rounded-full bg-[#f6f6f3] px-3.5 py-2 text-center text-[13px] font-bold text-[#050505] transition-colors hover:bg-[#dcdcd9]"
                    >
                      <Download
                        className="h-3.5 w-3.5 shrink-0"
                        aria-hidden="true"
                      />
                      <span>
                        {zh
                          ? "下载单文件 TailKitty.exe (1.60 MB)"
                          : "Download TailKitty.exe (1.60 MB)"}
                      </span>
                    </a>
                    <a
                      href={downloadHref("TailKitty-windows-x64.sha256")}
                      download="TailKitty-windows-x64.sha256"
                      className="inline-flex min-h-[44px] items-center justify-center gap-1.5 rounded-full bg-[#f6f6f3] px-3.5 py-2 text-center text-[13px] font-bold text-[#050505] transition-colors hover:bg-[#dcdcd9]"
                    >
                      <Download
                        className="h-3.5 w-3.5 shrink-0"
                        aria-hidden="true"
                      />
                      <span>
                        {zh ? "下载 .sha256 校验文件" : "Download .sha256 file"}
                      </span>
                    </a>
                  </div>
                </div>

                <ol className="list-decimal space-y-1.5 pl-5 leading-[1.5]">
                  <li>
                    {zh
                      ? "解压 TailKitty-windows-x64.zip（或直接保存单文件 TailKitty.exe），双击即可运行，无需安装任何额外运行时。"
                      : "Extract TailKitty-windows-x64.zip (or save standalone TailKitty.exe) and double-click to launch — zero extra runtime needed."}
                  </li>
                  <li>
                    {zh
                      ? "点击右下角系统托盘中的猫头图标即可切换黑猫 / 橘猫 / 奶牛猫、调节三级音量与打开偏好设置（Ctrl + Shift + O）。"
                      : "Click the system tray cat icon to switch cats, tune 3-tier volumes, or open Preferences (Ctrl + Shift + O)."}
                  </li>
                  <li>
                    {zh
                      ? "首次运行开源未签名构建若出现 SmartScreen 提示，点击「更多信息 → 仍要运行」即可。"
                      : "If Windows SmartScreen prompts on first launch, click “More info → Run anyway”."}
                  </li>
                </ol>

                <div className="pt-1">
                  <div className="mb-1.5 flex items-center justify-between gap-2">
                    <span className="text-[12px] font-bold text-[#050505]">
                      SHA-256 (Windows x64)
                    </span>
                    <button
                      type="button"
                      onClick={() => copyText("win-sha", WIN_SHA256_CHECKSUMS)}
                      className="inline-flex min-h-[36px] items-center gap-1 rounded-full bg-[#f6f6f3] px-3 py-1 text-[12px] font-bold text-[#050505] hover:bg-[#dcdcd9] cursor-pointer"
                    >
                      {copiedKey === "win-sha" ? (
                        <>
                          <Check className="h-3.5 w-3.5" />
                          {zh ? "已复制" : "Copied"}
                        </>
                      ) : (
                        <>
                          <Copy className="h-3.5 w-3.5" />
                          {zh ? "复制" : "Copy"}
                        </>
                      )}
                    </button>
                  </div>
                  <pre className="type-mono overflow-x-auto rounded-[12px] bg-[#f6f6f3] p-3 text-[11px] leading-[1.55] break-all whitespace-pre-wrap text-[#4c4c4a]">
                    <code>{WIN_SHA256_CHECKSUMS}</code>
                  </pre>
                </div>
              </div>
            )}

            {installTab === "src" && (
              <div className="space-y-4 rounded-[20px] bg-[#eaeaea] p-4 text-[14px] text-[#4c4c4a]">
                <div>
                  <div className="mb-1.5 flex items-center justify-between gap-2">
                    <span className="font-bold text-[#050505]">
                      {zh
                        ? "macOS 本地编译与通用 DMG 打包"
                        : "macOS build & Universal DMG packaging"}
                    </span>
                    <button
                      type="button"
                      onClick={() =>
                        copyText(
                          "src-mac",
                          zh ? MAC_SOURCE_CMD_ZH : MAC_SOURCE_CMD_EN,
                        )
                      }
                      className="inline-flex min-h-[36px] items-center gap-1 rounded-full bg-[#f6f6f3] px-3 py-1 text-[12px] font-bold text-[#050505] hover:bg-[#dcdcd9] cursor-pointer"
                    >
                      {copiedKey === "src-mac" ? (
                        <>
                          <Check className="h-3.5 w-3.5" />
                          {zh ? "已复制" : "Copied"}
                        </>
                      ) : (
                        <>
                          <Copy className="h-3.5 w-3.5" />
                          {zh ? "复制命令" : "Copy"}
                        </>
                      )}
                    </button>
                  </div>
                  <pre className="type-mono overflow-x-auto rounded-[12px] bg-[#f6f6f3] p-3 text-[12px] leading-[1.55] text-[#050505]">
                    <code>{zh ? MAC_SOURCE_CMD_ZH : MAC_SOURCE_CMD_EN}</code>
                  </pre>
                </div>

                <div>
                  <div className="mb-1.5 flex items-center justify-between gap-2">
                    <span className="font-bold text-[#050505]">
                      {zh
                        ? "Windows x64 原生单文件构建"
                        : "Windows x64 standalone build"}
                    </span>
                    <button
                      type="button"
                      onClick={() =>
                        copyText(
                          "src-win",
                          zh ? WIN_SOURCE_CMD_ZH : WIN_SOURCE_CMD_EN,
                        )
                      }
                      className="inline-flex min-h-[36px] items-center gap-1 rounded-full bg-[#f6f6f3] px-3 py-1 text-[12px] font-bold text-[#050505] hover:bg-[#dcdcd9] cursor-pointer"
                    >
                      {copiedKey === "src-win" ? (
                        <>
                          <Check className="h-3.5 w-3.5" />
                          {zh ? "已复制" : "Copied"}
                        </>
                      ) : (
                        <>
                          <Copy className="h-3.5 w-3.5" />
                          {zh ? "复制命令" : "Copy"}
                        </>
                      )}
                    </button>
                  </div>
                  <pre className="type-mono overflow-x-auto rounded-[12px] bg-[#f6f6f3] p-3 text-[12px] leading-[1.55] text-[#050505]">
                    <code>{zh ? WIN_SOURCE_CMD_ZH : WIN_SOURCE_CMD_EN}</code>
                  </pre>
                </div>
              </div>
            )}
          </div>
        </div>
      </dialog>
    </div>
  );
}
