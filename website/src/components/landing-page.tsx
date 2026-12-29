"use client";

import * as React from "react";
import Link from "next/link";
import {
  Check,
  Copy,
  Download,
  Globe,
  Menu,
  Play,
  Terminal,
  Volume2,
  X,
} from "lucide-react";
import { CatCanvas } from "@/components/cat-canvas";
import { useLocale } from "@/components/locale-provider";
import {
  AmberPawIcon,
  AppleLogo,
  GitHubLogo,
  TailKittyBrandMark,
  TapeAndToyBadge,
  TerracottaYarnIcon,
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
  GITHUB_DOWNLOAD_BASE,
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
  { clip: "stretch" },
  { clip: "meow", sound: "meow" },
  { clip: "purr-and-turn", sound: "purr" },
  { clip: "left-paw", sound: "click" },
  { clip: "roll", sound: "scroll" },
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

const SOUND_SAMPLES: { id: SoundItemId; zh: string; en: string; group: "action" | "voice" }[] = [
  { id: "click", zh: "拍爪", en: "Click", group: "action" },
  { id: "scroll", zh: "翻滚", en: "Scroll", group: "action" },
  { id: "drag", zh: "毛线", en: "Drag", group: "action" },
  { id: "meow", zh: "猫叫", en: "Meow", group: "voice" },
  { id: "purr", zh: "呼噜", en: "Purr", group: "voice" },
  { id: "dizzy", zh: "转晕", en: "Dizzy", group: "voice" },
];

const FAQ_ITEMS = [
  {
    qZh: "TailKitty 是什么？",
    qEn: "What is TailKitty?",
    aZh: "一只由纯 Rust、96×96 局部 SDF 与 tiny-skia 原生构建的桌面鼠标宠物。启动后一只白边贴纸猫会常驻在你的桌面上，100% 鼠标点击穿透，不拦截底层任何操作。",
    aEn: "A pure-Rust native desktop cursor companion rendered with a 96×96 local SDF and tiny-skia. It floats cleanly beside your pointer with 100% click-through and never steals window focus.",
  },
  {
    qZh: "支持哪些系统和芯片？",
    qEn: "Does it work on my computer?",
    aZh: "支持 macOS（Apple Silicon + Intel 通用包，4.75 MB DMG）与 Windows 10/11（x64 单文件，PerMonitorV2 高分屏感知），支持多显示器切换与最高 360 Hz 刷新率。",
    aEn: "Yes — macOS Universal (Apple Silicon & Intel, 4.75 MB DMG) and Windows 10/11 x64 with Per-Monitor DPI v2. Supports multi-display setups and up to 360 Hz refresh rates.",
  },
  {
    qZh: "三只猫的配色和音量怎么保存？",
    qEn: "How are the 3 cats saved?",
    aZh: "黑猫、橘猫与奶牛猫各自独立记忆毛色、眼色、体型以及猫叫/呼噜/转晕的开关与音量；总开关、操作音效、跟随手感与语言三只猫共享，切换与重启自动还原。",
    aEn: "Black, Orange, and Cow cats each remember their own coat, eyes, size, and voice levels independently, while master sound, action SFX, follow feel, and language stay shared.",
  },
  {
    qZh: "需要付费或订阅吗？",
    qEn: "Is it free or a subscription?",
    aZh: "完全免费且以 MIT 协议开源，没有订阅、没有账号登录、也没有功能付费墙。你可以直接打包运行，或按源码自由扩展新的猫猫花纹。",
    aEn: "100% free and MIT open-source — no subscriptions, no accounts, and no paywalls. Build locally from source or use the packaged Universal installer.",
  },
  {
    qZh: "会消耗很多内存或电量吗？",
    qEn: "Will it slow down my laptop?",
    aZh: "零 WebView 与零 Electron：实测驻留内存仅 18.69 MiB（比旧版降低 94.7%）。静坐自动降至 20 Hz、深睡降至 12 Hz、暂停或锁屏进入 0 Hz 零提交休眠，静音 3 秒自动释放声卡。",
    aEn: "Zero WebView or Electron overhead: 18.69 MiB resident memory (-94.7% vs v1). It scales down to 20 Hz when sitting, 12 Hz asleep, 0 Hz when paused/locked, and drops audio after 3s of silence.",
  },
  {
    qZh: "会联网或收集我的数据吗？",
    qEn: "Does it collect my data?",
    aZh: "绝不联网、绝不上传任何遥测。所有 16 段骨骼动画都在本地 CPU 实时演算，呼噜声与猫叫均由本地 Rust DSP 离线合成，配置仅保存在你本机目录。",
    aEn: "Never. Zero telemetry and zero network calls. All 16 skeletal animations and all purr/meow audio are synthesized 100% offline on your machine.",
  },
];

const SOURCE_CMD_ZH = `cd pawcursor-rs && cargo run --release -p paw-app

# 构建 macOS Universal (arm64 + x86_64) DMG 与 SHA-256
./scripts/package-macos-universal.sh
(cd dist && shasum -a 256 -c TailKitty-macos-universal.sha256)`;

const SOURCE_CMD_EN = `cd pawcursor-rs && cargo run --release -p paw-app

# Package macOS Universal (arm64 + x86_64) DMG & SHA-256
./scripts/package-macos-universal.sh
(cd dist && shasum -a 256 -c TailKitty-macos-universal.sha256)`;

const WIN_BUILD_CMD = `cd pawcursor-rs
cargo build --release --target x86_64-pc-windows-msvc -p paw-app

# 打包单文件 TailKitty.exe 与 SHA-256 (PowerShell)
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
  const [activeScene1Clip, setActiveScene1Clip] = React.useState<ClipId>("left-paw");
  const [mixer, setMixer] = React.useState<MixerState>(DEFAULT_MIXER_STATE);
  const [mobileMenuOpen, setMobileMenuOpen] = React.useState<boolean>(false);
  const [installTab, setInstallTab] = React.useState<"mac" | "win" | "src">("mac");
  const [copiedKey, setCopiedKey] = React.useState<string | null>(null);
  const [reducedMotion, setReducedMotion] = React.useState<boolean>(false);
  const [useReleaseCdn, setUseReleaseCdn] = React.useState<boolean>(false);

  const installDialogRef = React.useRef<HTMLDialogElement | null>(null);

  React.useEffect(() => {
    const host = window.location.hostname;
    if (host !== "localhost" && host !== "127.0.0.1") {
      setUseReleaseCdn(true);
    }
  }, []);

  const downloadHref = React.useCallback(
    (filename: string) =>
      useReleaseCdn
        ? `${GITHUB_DOWNLOAD_BASE}/${filename}`
        : `/downloads/${filename}`,
    [useReleaseCdn],
  );

  React.useEffect(() => {
    const mq = window.matchMedia("(prefers-reduced-motion: reduce)");
    setReducedMotion(mq.matches);
    const onChange = (e: MediaQueryListEvent) => setReducedMotion(e.matches);
    mq.addEventListener("change", onChange);
    return () => mq.removeEventListener("change", onChange);
  }, []);

  // Auto-open download dialog when arriving via `/?download=mac` (e.g. from Playground "获取应用")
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

  const playAudition = (item: SoundItemId, spOverride?: SpeciesId) => {
    const gain = computeEffectiveVolume(mixer, item, true);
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
      window.setTimeout(() => setCopiedKey((k) => (k === key ? null : k)), 1800);
    } catch {
      // clipboard unavailable
    }
  };

  const heroClip = HERO_CYCLE[heroIdx]?.clip ?? "stretch";

  return (
    <div className="min-h-dvh bg-[#eaeaea] text-[#050505]">
      <a href="#hero-heading" className="skip-link">
        {zh ? "跳至主内容" : "Skip to main content"}
      </a>

      {/* Top Header — faithful to catcursor.space (68px height, pill nav, rotated New badge) */}
      <header className="edge-pad flex h-[76px] items-center justify-between gap-4 pt-4">
        <Link href="/" className="inline-flex items-center rounded-[12px]">
          <TailKittyBrandMark />
        </Link>

        <nav
          aria-label={zh ? "主导航" : "Primary"}
          className="hidden items-center gap-2 md:flex"
        >
          <button
            type="button"
            onClick={toggleLocale}
            className="pill-nav"
            aria-label={zh ? "Switch to English" : "切换为中文"}
          >
            <Globe className="h-4 w-4 text-[#4c4c4a]" aria-hidden="true" />
            <span>{zh ? "EN" : "中文"}</span>
          </button>

          <a href="#scene-cats" className="pill-nav relative">
            <span>{zh ? "三只猫" : "3 Cats"}</span>
            <span className="absolute -top-2 -right-2 rotate-[8deg] rounded-[10px] bg-[#e9b53a] px-2 text-[12px] font-bold leading-[20px] text-[#050505]">
              {zh ? "3只" : "New"}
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

        {/* Mobile menu trigger */}
        <div className="flex items-center gap-2 md:hidden">
          <a
            href={GITHUB_REPO_URL}
            target="_blank"
            rel="noopener noreferrer"
            aria-label="GitHub (zijian567/TailKitty)"
            className="pill-nav h-10 w-10 px-0"
          >
            <GitHubLogo className="h-[18px] w-[18px]" />
          </a>
          <button
            type="button"
            onClick={toggleLocale}
            className="pill-nav h-10 px-3 text-[13px]"
          >
            {zh ? "EN" : "中文"}
          </button>
          <button
            type="button"
            onClick={() => setMobileMenuOpen((v) => !v)}
            className="pill-nav h-10 w-10 px-0"
            aria-expanded={mobileMenuOpen}
            aria-label={zh ? "打开菜单" : "Toggle navigation menu"}
          >
            {mobileMenuOpen ? <X className="h-5 w-5" /> : <Menu className="h-5 w-5" />}
          </button>
        </div>
      </header>

      {/* Mobile slide-down nav pills */}
      {mobileMenuOpen && (
        <div className="edge-pad pb-4 md:hidden">
          <div className="flex flex-wrap gap-2 rounded-[22px] bg-[#f6f6f3] p-3">
            <a
              href="#scene-cats"
              onClick={() => setMobileMenuOpen(false)}
              className="pill-nav bg-[#eaeaea]"
            >
              {zh ? "三只猫 & 色卡" : "3 Cats & Swatches"}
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
            <a
              href={GITHUB_REPO_URL}
              target="_blank"
              rel="noopener noreferrer"
              onClick={() => setMobileMenuOpen(false)}
              className="pill-nav bg-[#eaeaea]"
            >
              <GitHubLogo className="h-4 w-4" />
              <span>GitHub</span>
            </a>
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

      {/* MAIN HERO — exact 2-column rhythm of catcursor.space */}
      <main>
        <section className="edge-pad pt-5 pb-4 lg:pt-6 lg:pb-6">
          <div className="grid grid-cols-1 items-center gap-8 lg:grid-cols-[minmax(0,540px)_minmax(0,1fr)] lg:gap-12">
            {/* Left Column: Massive H1, Lead, Iconic #f6f6f3 Download Card with Tape & Toy */}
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

              <p className="mt-4 max-w-[46ch] text-[17px] leading-[1.5] text-[#4c4c4a]">
                {zh
                  ? "TailKitty 把一只纯 Rust 白边贴纸猫直接养在系统桌面上。它跟着你的指针漫步飞奔，点击时伸爪拍击，滚轮时团身翻滚，停下来就蜷成一团打盹。"
                  : "TailKitty puts a tiny pure-Rust die-cut cat right beside your desktop cursor. It walks where you point, swats when you click, rolls on scroll, and naps when you stop."}
              </p>

              {/* Signature #f6f6f3 28px Card with tilted tape & swaying feather toy */}
              <div className="relative mt-6 rounded-[28px] bg-[#f6f6f3] p-6 sm:p-8">
                <TapeAndToyBadge
                  label={zh ? "TailKitty 2.0 纯 Rust!" : "TailKitty 2.0 is live!"}
                />

                {/* Free / Open-source hero badge matching $5 typography rhythm */}
                <div className="flex flex-wrap items-end gap-4">
                  <span className="hero-price text-[#050505]">
                    {zh ? "免费" : "Free"}
                  </span>
                  <span className="pb-1 text-[15px] leading-[1.35] text-[#4c4c4a]">
                    {zh ? (
                      <>
                        MIT 开源 · 纯离线。
                        <br />
                        零 WebView，仅 4.46 MB。
                      </>
                    ) : (
                      <>
                        MIT open-source &amp; offline.
                        <br />
                        Zero WebView, 4.46 MB.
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
                        ? "黑猫、橘猫与奶牛猫，15 套独立色卡与体型"
                        : "Black, Orange & Cow cats with 15 coat swatches"}
                    </span>
                  </li>
                  <li className="flex items-center gap-3">
                    <AmberPawIcon />
                    <span>
                      {zh
                        ? "离线合成 27 Hz 呼噜音效，随时暂停进入 0 Hz"
                        : "Offline 27 Hz purr synth, pause to 0 Hz any time"}
                    </span>
                  </li>
                </ul>

                {/* Get it for + 3 black 52px pills */}
                <div className="mt-5">
                  <div className="text-[14px] font-bold text-[#050505]">
                    {zh ? "选择平台获取" : "Get it for"}
                  </div>
                  <div className="mt-2.5 grid grid-cols-3 gap-2.5">
                    <button
                      type="button"
                      onClick={() => openInstallDialog("mac")}
                      className="pill-nav pill-ink h-[50px] rounded-[25px] px-3 text-[15px]"
                    >
                      <AppleLogo className="h-4.5 w-4.5" />
                      <span>Mac</span>
                    </button>
                    <button
                      type="button"
                      onClick={() => openInstallDialog("win")}
                      className="pill-nav pill-ink h-[50px] rounded-[25px] px-3 text-[15px]"
                    >
                      <WindowsLogo className="h-4 w-4" />
                      <span>Windows</span>
                    </button>
                    <button
                      type="button"
                      onClick={() => openInstallDialog("src")}
                      className="pill-nav pill-ink h-[50px] rounded-[25px] px-3 text-[15px]"
                    >
                      <Terminal className="h-4 w-4" aria-hidden="true" />
                      <span>{zh ? "源码" : "Source"}</span>
                    </button>
                  </div>
                </div>

                {/* Full-width 52px Amber Pill -> Live Playground */}
                <Link
                  href="/playground"
                  className="pill-nav pill-amber mt-2.5 flex h-[52px] w-full rounded-[26px] text-[16px]"
                >
                  {zh ? "在线打开互动沙盒试玩" : "Try it live in the Playground"}
                </Link>

                <p className="mt-3.5 text-[13px] leading-[1.55] text-[#4c4c4a]">
                  <span>{zh ? "直接下载：" : "Direct: "}</span>
                  <a
                    href={downloadHref("TailKitty-macos-universal.dmg")}
                    download="TailKitty-macos-universal.dmg"
                    className="font-bold text-[#050505] underline decoration-[#050505]/60 underline-offset-3 hover:decoration-[#050505]"
                  >
                    {zh ? "macOS (.dmg · 4.75 MB)" : "macOS (.dmg · 4.75 MB)"}
                  </a>
                  {" · "}
                  <a
                    href={downloadHref("TailKitty-windows-x64.zip")}
                    download="TailKitty-windows-x64.zip"
                    className="font-bold text-[#050505] underline decoration-[#050505]/60 underline-offset-3 hover:decoration-[#050505]"
                  >
                    {zh ? "Windows (.zip · 822 KB)" : "Windows (.zip · 822 KB)"}
                  </a>
                  {" · "}
                  <button
                    type="button"
                    onClick={() => openInstallDialog("mac")}
                    className="underline decoration-[#4c4c4a] underline-offset-3 hover:text-[#050505] cursor-pointer"
                  >
                    {zh ? "SHA-256 与说明" : "SHA-256 & help"}
                  </button>
                </p>
              </div>
            </div>

            {/* Right Column: Giant LIVE Real-WASM Cat on Tilted #e9b53a Amber Oval Mat */}
            <div className="flex flex-col items-center justify-center">
              <div className="relative flex w-full max-w-[520px] flex-col items-center justify-center py-2">
                {/* Signature tilted warm amber oval mat (#e9b53a) */}
                <div
                  aria-hidden="true"
                  className="absolute bottom-[20%] h-[112px] w-[82%] max-w-[420px] rounded-[50%] bg-[#e9b53a] sm:h-[144px]"
                />

                {/* Giant live real Rust SDF + tiny-skia cat */}
                <button
                  type="button"
                  onClick={() => {
                    const nextIdx = (heroIdx + 1) % HERO_CYCLE.length;
                    setHeroIdx(nextIdx);
                    const snd = HERO_CYCLE[nextIdx]?.sound;
                    if (snd) playAudition(snd);
                  }}
                  className="relative z-10 cursor-pointer rounded-[28px] transition-transform duration-150 active:scale-[0.98]"
                  aria-label={
                    zh
                      ? "点击切换首页实机猫咪动作"
                      : "Click giant cat to cycle live Rust SDF animation"
                  }
                >
                  <CatCanvas
                    speciesId={currentSpecies.id}
                    primaryColor={primaryOverride}
                    eyeColor={eyeOverride}
                    clip={heroClip}
                    direction="down-right"
                    paused={reducedMotion}
                    scale={1.72}
                    width={390}
                    height={320}
                    className="max-w-full h-auto"
                    ariaLabel={
                      zh
                        ? `TailKitty 原生 Rust SDF 实时渲染的${currentSpecies.nameZh}`
                        : `TailKitty live Rust SDF rendered ${currentSpecies.nameEn}`
                    }
                  />
                </button>

                {/* Minimal species switcher pills tucked cleanly under the amber mat */}
                <div
                  role="group"
                  aria-label={zh ? "切换首页展示猫咪" : "Switch hero cat species"}
                  className="relative z-10 mt-1 flex items-center gap-2"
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
                          playAudition("meow", sp.id);
                        }}
                        className={`rounded-full px-3.5 py-1 text-[13px] font-bold transition-colors cursor-pointer ${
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
                    ? "原生 Rust 96×96 SDF 实时渲染 · 点一点猫咪换动作"
                    : "Live Rust 96×96 SDF WebAssembly · Click the cat to play"}
                </p>
              </div>
            </div>
          </div>

          {/* Bottom-center Orange Tabby + Terracotta Yarn Ball "SCROLL DOWN ↓" cue (exact catcursor.space touch) */}
          <div className="mt-2 flex flex-col items-center justify-center">
            <a
              href="#scene-moves"
              className="group flex flex-col items-center gap-0.5 rounded-[24px] px-4 py-1 transition-transform hover:translate-y-0.5"
            >
              <span className="rounded-full border-2 border-[#050505] bg-[#f6f6f3] px-3 py-0.5 text-[11px] font-bold tracking-[0.04em] text-[#050505]">
                {zh ? "向下滚动 ↓" : "SCROLL DOWN ↓"}
              </span>
              <div className="flex items-end gap-1">
                <div className="pb-1.5">
                  <TerracottaYarnIcon size={36} />
                </div>
                <CatCanvas
                  speciesId="orange-cat"
                  clip="walk"
                  direction="down-left"
                  paused={reducedMotion}
                  scale={0.56}
                  width={92}
                  height={84}
                  ariaLabel={zh ? "橘猫与毛线球向下导引" : "Orange cat scroll guide"}
                />
              </div>
            </a>
          </div>
        </section>

        {/* 4-SCENE ALTERNATING VISUAL TOUR — border-top 2px solid #d4d4d1 */}
        <div className="border-t-2 border-[#d4d4d1]">
          {/* Scene 1: Visual Left / Copy Right — It reacts to everything you do */}
          <section
            id="scene-moves"
            className="edge-pad py-16 lg:py-24"
          >
            <div className="mx-auto grid max-w-[1380px] grid-cols-1 items-center gap-10 lg:grid-cols-[minmax(0,1.15fr)_minmax(0,420px)] lg:gap-16">
              {/* Framed live 6-behavior interactive preview (exact #f6f6f3 6px frame + 28px radius + soft shadow) */}
              <div className="shot-frame p-5 sm:p-7">
                <div className="mb-4 flex items-center justify-between gap-2">
                  <span className="text-[14px] font-bold text-[#050505]">
                    {zh ? "实机 6 类核心桌面反馈（点击可试听）" : "Live desktop reactions (click any tile)"}
                  </span>
                  <span className="type-mono rounded-full bg-[#eaeaea] px-2.5 py-0.5 text-[12px] text-[#4c4c4a]">
                    paw-core · 16 clips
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
                          if (m.sound) playAudition(m.sound);
                        }}
                        className={`flex flex-col items-center rounded-[20px] p-3 transition-colors cursor-pointer ${
                          selected
                            ? "bg-[#e9b53a]/30 ring-2 ring-[#e9b53a]"
                            : "bg-[#eaeaea] hover:bg-[#dcdcd9]"
                        }`}
                      >
                        <CatCanvas
                          speciesId={currentSpecies.id}
                          primaryColor={primaryOverride}
                          eyeColor={eyeOverride}
                          clip={m.clip}
                          direction="down-right"
                          paused={reducedMotion}
                          scale={0.68}
                          width={140}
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
                  {zh ? "你的每一次操作，它都有回应" : "It reacts to everything you do"}
                </h2>
                <p className="mt-5 text-[18px] leading-[1.55] text-[#4c4c4a]">
                  {zh
                    ? "鼠标微移时轻快漫步，长距移动自动切换飞奔。左键、右键、中键分别触发左爪、右爪和双爪扑击，滚轮滚动团身翻滚，轻晃鼠标开心呼噜冒爱心，猛晃则晕头转向摔倒冒金星，停下来片刻便乖巧端坐、趴下呼呼大睡。"
                    : "It walks on gentle moves and breaks into a gallop across screens. Left, right, and middle clicks trigger paw swats; scroll curls it into a ball; gentle wiggles spark purrs and hearts; hard shakes make it spin dizzy; and pausing lets it sit, curl up, and nap."}
                </p>
                <div className="mt-6">
                  <Link href="/playground" className="pill-nav">
                    {zh ? "去沙盒亲手试一试 →" : "Try every move in Playground →"}
                  </Link>
                </div>
              </div>
            </div>
          </section>

          {/* Scene 2: Copy Left / Visual Right — Pick your cat and make it yours */}
          <section
            id="scene-cats"
            className="edge-pad border-t-2 border-[#d4d4d1] py-16 lg:py-24"
          >
            <div className="mx-auto grid max-w-[1380px] grid-cols-1 items-center gap-10 lg:grid-cols-[minmax(0,420px)_minmax(0,1.15fr)] lg:gap-16">
              <div className="order-2 lg:order-1">
                <h2 className="scene-h2 text-[#050505]">
                  {zh ? "三只猫，15 套配色随心换" : "Pick your cat and make it yours"}
                </h2>
                <p className="mt-5 text-[18px] leading-[1.55] text-[#4c4c4a]">
                  {zh
                    ? "内置黑猫、橘猫（虎斑与环纹尾、低沉嗓音）与奶牛猫（黑白花斑、白围兜与白袜、活泼高音）。在菜单栏或偏好设置中随时无感切换，每只猫独立记忆自己的毛色、眼圈颜色、体型与角色音量。"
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

              {/* Framed Live Species & 15-Swatch Picker */}
              <div className="shot-frame order-1 p-5 sm:p-7 lg:order-2">
                <div className="grid grid-cols-3 gap-2.5">
                  {SPECIES_CATALOG.map((sp) => {
                    const selected = sp.id === speciesId;
                    const sw =
                      sp.swatches.find((item) => item.id === swatchBySpecies[sp.id]) ??
                      sp.swatches[0];
                    const pOv = sw.id.endsWith("-default") ? null : sw.primary;
                    const eOv = sw.id.endsWith("-default") ? null : sw.eye;
                    return (
                      <button
                        key={sp.id}
                        type="button"
                        onClick={() => {
                          setSpeciesId(sp.id);
                          playAudition("meow", sp.id);
                        }}
                        className={`flex flex-col items-center rounded-[20px] p-3 transition-all cursor-pointer ${
                          selected
                            ? "bg-[#eaeaea] ring-[2.5px] ring-[#e9b53a]"
                            : "bg-[#eaeaea]/65 hover:bg-[#dcdcd9]"
                        }`}
                      >
                        <CatCanvas
                          speciesId={sp.id}
                          primaryColor={pOv}
                          eyeColor={eOv}
                          clip={selected ? "walk" : "idle"}
                          direction="down-right"
                          paused={reducedMotion}
                          scale={0.72}
                          width={144}
                          height={124}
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

                {/* 5 Authentic Swatches for Current Cat */}
                <div className="mt-5 rounded-[20px] bg-[#eaeaea] p-4">
                  <div className="mb-3 flex items-center justify-between text-[13px]">
                    <span className="font-bold text-[#050505]">
                      {zh
                        ? `${currentSpecies.nameZh}色卡预设（prefs_shared.rs）`
                        : `${currentSpecies.nameEn} swatches (prefs_shared.rs)`}
                    </span>
                    <span className="type-mono text-[12px] text-[#4c4c4a]">
                      {currentSwatch.primary} / {currentSwatch.eye}
                    </span>
                  </div>
                  <div className="grid grid-cols-5 gap-2">
                    {currentSpecies.swatches.map((sw) => {
                      const active = sw.id === currentSwatch.id;
                      return (
                        <button
                          key={sw.id}
                          type="button"
                          onClick={() =>
                            setSwatchBySpecies((prev) => ({
                              ...prev,
                              [currentSpecies.id]: sw.id,
                            }))
                          }
                          className={`flex flex-col items-center gap-1.5 rounded-[14px] p-2 transition-colors cursor-pointer ${
                            active
                              ? "bg-[#f6f6f3] ring-2 ring-[#e9b53a]"
                              : "hover:bg-[#dcdcd9]"
                          }`}
                        >
                          <span
                            className="relative flex h-9 w-9 items-center justify-center rounded-full border-2 border-[#f6f6f3] shadow-xs"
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
                          <span className="truncate max-w-full text-[11px] font-bold text-[#050505]">
                            {zh ? sw.nameZh : sw.nameEn}
                          </span>
                        </button>
                      );
                    })}
                  </div>
                </div>
              </div>
            </div>
          </section>

          {/* Scene 3: Visual Left / Copy Right — Loud, quiet, or paused (Real Rust DSP Synth!) */}
          <section
            id="scene-audio"
            className="edge-pad border-t-2 border-[#d4d4d1] py-16 lg:py-24"
          >
            <div className="mx-auto grid max-w-[1380px] grid-cols-1 items-center gap-10 lg:grid-cols-[minmax(0,1.15fr)_minmax(0,420px)] lg:gap-16">
              {/* Framed TailKitty Sound Settings Panel with live dsp.rs WASM auditions */}
              <div className="shot-frame p-5 sm:p-7 space-y-4">
                <div className="flex items-center justify-between gap-3">
                  <div className="flex items-center gap-2.5">
                    <Volume2 className="h-5 w-5 text-[#050505]" aria-hidden="true" />
                    <span className="text-[16px] font-bold text-[#050505]">
                      {zh ? "声音与三级音量" : "Sound & 3-Tier Volume"}
                    </span>
                  </div>
                  <div className="flex items-center gap-2.5">
                    <span className="type-mono text-[13px] font-semibold text-[#050505]">
                      {mixer.masterVolume}%
                    </span>
                    <Switch
                      checked={mixer.masterEnabled}
                      onCheckedChange={(v) =>
                        setMixer((p) => ({ ...p, masterEnabled: v }))
                      }
                      aria-label={zh ? "声音总开关" : "Master sound switch"}
                    />
                  </div>
                </div>

                {/* Master + 2 Group Sliders */}
                <div className="space-y-3 rounded-[20px] bg-[#eaeaea] p-4">
                  <div className="grid grid-cols-[110px_1fr_42px] items-center gap-3 text-[13px]">
                    <span className="font-bold text-[#050505]">
                      {zh ? "总音量" : "Master"}
                    </span>
                    <Slider
                      aria-label={zh ? "总音量" : "Master volume"}
                      min={0}
                      max={100}
                      step={1}
                      value={[mixer.masterVolume]}
                      onValueChange={([v]) =>
                        setMixer((p) => ({ ...p, masterVolume: v }))
                      }
                    />
                    <span className="type-mono text-right text-[#4c4c4a]">
                      {mixer.masterVolume}%
                    </span>
                  </div>
                  <div className="grid grid-cols-[110px_1fr_42px] items-center gap-3 text-[13px]">
                    <span className="font-bold text-[#050505]">
                      {zh ? "操作音效" : "Action SFX"}
                    </span>
                    <Slider
                      aria-label={zh ? "操作音效分组" : "Action SFX group"}
                      min={0}
                      max={100}
                      step={1}
                      value={[mixer.actionGroupVolume]}
                      onValueChange={([v]) =>
                        setMixer((p) => ({ ...p, actionGroupVolume: v }))
                      }
                    />
                    <span className="type-mono text-right text-[#4c4c4a]">
                      {mixer.actionGroupVolume}%
                    </span>
                  </div>
                  <div className="grid grid-cols-[110px_1fr_42px] items-center gap-3 text-[13px]">
                    <span className="font-bold text-[#050505]">
                      {zh ? `${currentSpecies.nameZh}声音` : `${currentSpecies.nameEn}`}
                    </span>
                    <Slider
                      aria-label={zh ? "角色声音分组" : "Species voice group"}
                      min={0}
                      max={100}
                      step={1}
                      value={[mixer.speciesGroupVolume]}
                      onValueChange={([v]) =>
                        setMixer((p) => ({ ...p, speciesGroupVolume: v }))
                      }
                    />
                    <span className="type-mono text-right text-[#4c4c4a]">
                      {mixer.speciesGroupVolume}%
                    </span>
                  </div>
                </div>

                {/* 6 Real Rust dsp.rs Audition Pills */}
                <div className="grid grid-cols-2 gap-2 sm:grid-cols-3">
                  {SOUND_SAMPLES.map((s) => {
                    const eff = Math.round(
                      computeEffectiveVolume(mixer, s.id, true) * 100,
                    );
                    return (
                      <button
                        key={s.id}
                        type="button"
                        disabled={eff === 0}
                        onClick={() => playAudition(s.id)}
                        className="flex items-center justify-between rounded-[16px] bg-[#eaeaea] px-3.5 py-2.5 text-left transition-colors hover:bg-[#e9b53a] disabled:opacity-40 cursor-pointer"
                      >
                        <span className="inline-flex items-center gap-1.5 text-[13px] font-bold text-[#050505]">
                          <Play className="h-3.5 w-3.5 fill-current" aria-hidden="true" />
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
                  {zh ? "响亮、轻柔，或随时安静" : "Loud, quiet, or paused"}
                </h2>
                <p className="mt-5 text-[18px] leading-[1.55] text-[#4c4c4a]">
                  {zh
                    ? "没有外部 MP3 采样，全部音效由本地 Rust DSP（cpal + rtrb）无锁实时合成：27 Hz 胸腔呼噜与随角色变调的三共振峰猫叫。总音量 × 操作音效 × 单项音量按 1% 精调，静音 3 秒自动释放硬件，按 ⌘⇧P 随时一键休眠。"
                    : "Zero audio files bundled — every 27 Hz purr, formant meow, paw tap, and roll is synthesized live by TailKitty's lock-free Rust DSP engine. Fine-tune 3 volume tiers in 1% steps, auto-release hardware after 3s of silence, or press ⌘⇧P to pause."}
                </p>
                <div className="mt-5 flex flex-wrap gap-2">
                  {SHORTCUTS.map((sc) => (
                    <span
                      key={sc.keys}
                      className="type-mono rounded-full bg-[#f6f6f3] px-3 py-1 text-[12px] font-semibold text-[#050505]"
                    >
                      {sc.keys.replace(" / Ctrl", "")}
                    </span>
                  ))}
                </div>
              </div>
            </div>
          </section>

          {/* Scene 4: Copy Left / Visual Right — Pure Rust Native Architecture & M5 Benchmarks */}
          <section
            id="scene-rust"
            className="edge-pad border-t-2 border-[#d4d4d1] py-16 lg:py-24"
          >
            <div className="mx-auto grid max-w-[1380px] grid-cols-1 items-center gap-10 lg:grid-cols-[minmax(0,420px)_minmax(0,1.15fr)] lg:gap-16">
              <div className="order-2 lg:order-1">
                <h2 className="scene-h2 text-[#050505]">
                  {zh ? "纯 Rust 原生引擎，轻到几乎感觉不到" : "Pure Rust native, light as a feather"}
                </h2>
                <p className="mt-5 text-[18px] leading-[1.55] text-[#4c4c4a]">
                  {zh
                    ? "告别动辄 300 MB+ 的 Electron / WebView。TailKitty v2 采用五层纯 Rust 原生架构（AppKit NSPanel / Win32 Layered HWND），默认 192px 光栅 P95 仅 361.9 µs，核心与 SDF 热路径零堆分配，123 项自动化与 0/15,517 遮挡回归全部通过。"
                    : "No bloated WebView or Electron. Five focused Rust crates drive native AppKit NSPanel and Win32 Layered windows at 361.9 µs P95 default raster, zero core/SDF heap allocations, 123/123 passing tests, and 0/15,517 SDF occlusion flips."}
                </p>
                <div className="mt-6">
                  <Link href="/playground#sheet" className="pill-nav">
                    {zh ? "打开 16 段骨骼帧表检视器 →" : "Inspect 16 clips & bones →"}
                  </Link>
                </div>
              </div>

              {/* Framed Empirical M5 Benchmark Table */}
              <div className="shot-frame order-1 overflow-hidden p-5 sm:p-6 lg:order-2">
                <div className="mb-3 flex flex-wrap items-center justify-between gap-2">
                  <span className="text-[14px] font-bold text-[#050505]">
                    {zh ? "v1 Tauri WebView vs. v2 纯 Rust 实测" : "v1 WebView vs. v2 Pure Rust"}
                  </span>
                  <span className="type-mono rounded-full bg-[#e9b53a] px-2.5 py-0.5 text-[12px] font-bold text-[#050505]">
                    M5 Verified
                  </span>
                </div>
                <div className="overflow-x-auto">
                  <table className="w-full border-collapse text-left text-[13px]">
                    <caption className="sr-only">
                      {zh ? "TailKitty v1 与 v2 纯 Rust 性能实测对比" : "TailKitty v1 vs v2 benchmarks"}
                    </caption>
                    <thead>
                      <tr className="border-b border-[#d4d4d1] text-[#4c4c4a]">
                        <th scope="col" className="py-2 pr-3 font-bold">
                          {zh ? "指标" : "Metric"}
                        </th>
                        <th scope="col" className="py-2 pr-3 font-bold">
                          v1
                        </th>
                        <th scope="col" className="py-2 font-bold text-[#050505]">
                          v2 Pure Rust
                        </th>
                      </tr>
                    </thead>
                    <tbody className="divide-y divide-[#d4d4d1]/70">
                      {BENCHMARK_ROWS.slice(0, 6).map((row) => (
                        <tr key={row.dimensionEn}>
                          <th scope="row" className="py-2.5 pr-3 font-semibold text-[#050505]">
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
                <p className="mt-3 text-[12px] leading-[1.45] text-[#4c4c4a]">
                  {zh
                    ? "数据来自 docs/M5_FINAL_ACCEPTANCE.md（Apple Silicon 120 Hz Retina）；120 Hz 连续 CPU 功耗与正式公证签名仍在持续收尾。"
                    : "Measured on Apple Silicon 120 Hz Retina (docs/M5_FINAL_ACCEPTANCE.md); continuous 120 Hz CPU optimization & Developer ID notarization remain tracked."}
                </p>
              </div>
            </div>
          </section>
        </div>

        {/* 3-COLUMN FAQ GRID — exact catcursor.space .about rhythm */}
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
                <h3 className="text-[22px] font-bold leading-[1.22] tracking-[-0.015em] text-[#050505]">
                  {zh ? item.qZh : item.qEn}
                </h3>
                <p className="mt-3 text-[17px] leading-[1.52] text-[#4c4c4a]">
                  {zh ? item.aZh : item.aEn}
                </p>
              </div>
            ))}
          </div>
        </section>
      </main>

      {/* Minimal Footer matching catcursor.space */}
      <footer className="edge-pad border-t-2 border-[#d4d4d1] py-8 text-[14px] text-[#4c4c4a]">
        <div className="flex flex-wrap items-center justify-between gap-4">
          <span>
            TailKitty v2.0.0 · <code className="type-mono">space.aimouse.pawcursor</code> · MIT License
          </span>
          <div className="flex flex-wrap items-center gap-5">
            <Link href="/playground" className="hover:text-[#050505]">
              {zh ? "互动沙盒" : "Playground"}
            </Link>
            <Link href="/playground#sheet" className="hover:text-[#050505]">
              {zh ? "骨骼帧表" : "Sprite sheet"}
            </Link>
            <a
              href={GITHUB_REPO_URL}
              target="_blank"
              rel="noopener noreferrer"
              className="hover:text-[#050505]"
            >
              GitHub
            </a>
            <button
              type="button"
              onClick={() => openInstallDialog("mac")}
              className="hover:text-[#050505] cursor-pointer"
            >
              {zh ? "安装与 SHA-256" : "Install & SHA-256"}
            </button>
          </div>
        </div>
      </footer>

      {/* Native <dialog> Install, SHA-256 & Source Build Sheet */}
      <dialog
        ref={installDialogRef}
        aria-labelledby="install-dialog-title"
        onClick={(e) => {
          if (e.target === installDialogRef.current) {
            installDialogRef.current?.close();
          }
        }}
        className="m-auto w-[calc(100%-32px)] max-w-[620px] rounded-[28px] bg-[#f6f6f3] p-0 text-[#050505] shadow-[0_24px_60px_rgba(0,0,0,0.24)] backdrop:bg-black/35 backdrop:backdrop-blur-xs"
      >
        <div className="p-6 sm:p-8">
          <div className="flex items-start justify-between gap-4">
            <div>
              <h2
                id="install-dialog-title"
                className="text-[26px] font-bold tracking-[-0.025em] text-[#050505]"
              >
                {zh ? "安装 TailKitty v2.0" : "Install TailKitty v2.0"}
              </h2>
              <p className="mt-1 text-[14px] text-[#4c4c4a]">
                {zh
                  ? "纯离线原生安装包 · 保留原应用标识 space.aimouse.pawcursor · "
                  : "Offline native builds · Preserves space.aimouse.pawcursor · "}
                <a
                  href={GITHUB_RELEASES_URL}
                  target="_blank"
                  rel="noopener noreferrer"
                  className="font-semibold text-[#050505] underline decoration-[#050505]/50 underline-offset-3 hover:decoration-[#050505]"
                >
                  GitHub Releases ↗
                </a>
              </p>
            </div>
            <button
              type="button"
              onClick={() => installDialogRef.current?.close()}
              aria-label={zh ? "关闭弹窗" : "Close dialog"}
              className="flex h-10 w-10 items-center justify-center rounded-full bg-[#eaeaea] text-[#050505] hover:bg-[#dcdcd9] cursor-pointer"
            >
              <X className="h-5 w-5" />
            </button>
          </div>

          {/* Platform selector pills */}
          <div className="mt-5 flex flex-wrap gap-2">
            {(
              [
                { id: "mac", label: "macOS Universal" },
                { id: "win", label: "Windows x64" },
                { id: "src", label: zh ? "Rust 源码构建" : "Build from source" },
              ] as const
            ).map((t) => (
              <button
                key={t.id}
                type="button"
                onClick={() => setInstallTab(t.id)}
                className={`pill-nav h-10 px-4 text-[14px] ${
                  installTab === t.id ? "pill-amber" : "bg-[#eaeaea]"
                }`}
              >
                {t.label}
              </button>
            ))}
          </div>

          <div className="mt-5 space-y-4">
            {installTab === "mac" && (
              <div className="space-y-3.5 rounded-[20px] bg-[#eaeaea] p-4 text-[14px] text-[#4c4c4a]">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <span className="font-bold text-[#050505]">
                    TailKitty-macos-universal.dmg
                  </span>
                  <span className="type-mono text-[12px]">4.75 MB · arm64 + x86_64</span>
                </div>

                {/* Primary & Secondary Real Installer Download Buttons */}
                <div className="space-y-2 pt-0.5">
                  <a
                    href={downloadHref("TailKitty-macos-universal.dmg")}
                    download="TailKitty-macos-universal.dmg"
                    className="pill-nav pill-ink flex h-[50px] w-full items-center justify-center gap-2 rounded-[25px] text-[15px]"
                  >
                    <Download className="h-4 w-4" aria-hidden="true" />
                    <span>
                      {zh
                        ? "下载 macOS 通用安装包 (.dmg · 4.75 MB)"
                        : "Download macOS Universal (.dmg · 4.75 MB)"}
                    </span>
                  </a>

                  <div className="grid grid-cols-1 gap-2 sm:grid-cols-2">
                    <a
                      href={downloadHref("TailKitty-macos-universal.zip")}
                      download="TailKitty-macos-universal.zip"
                      className="inline-flex h-[40px] items-center justify-center gap-1.5 rounded-full bg-[#f6f6f3] px-3.5 text-[13px] font-bold text-[#050505] transition-colors hover:bg-[#dcdcd9]"
                    >
                      <Download className="h-3.5 w-3.5" aria-hidden="true" />
                      <span>
                        {zh
                          ? "下载 .zip 免挂载包 (3.41 MB)"
                          : "Download .zip bundle (3.41 MB)"}
                      </span>
                    </a>
                    <a
                      href={downloadHref("TailKitty-macos-universal.sha256")}
                      download="TailKitty-macos-universal.sha256"
                      className="inline-flex h-[40px] items-center justify-center gap-1.5 rounded-full bg-[#f6f6f3] px-3.5 text-[13px] font-bold text-[#050505] transition-colors hover:bg-[#dcdcd9]"
                    >
                      <Download className="h-3.5 w-3.5" aria-hidden="true" />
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
                      ? "推出磁盘映像后从「应用程序」启动，点击顶部菜单栏猫头图标切猫、调音量与打开偏好设置。"
                      : "Eject the disk image, launch TailKitty, and click the menu bar cat icon for species & settings."}
                  </li>
                  <li>
                    {zh ? (
                      <>
                        本地安装包采用 Ad-Hoc 签名，首次打开若遇系统拦截，可在「系统设置 → 隐私与安全性」点击「仍要打开」，或执行{" "}
                        <code className="type-mono rounded bg-[#f6f6f3] px-1.5 py-0.5 text-[12px] text-[#050505]">
                          xattr -cr /Applications/TailKitty.app
                        </code>
                        。
                      </>
                    ) : (
                      <>
                        For local ad-hoc signed builds, if Gatekeeper prompts on first launch, click &ldquo;Open Anyway&rdquo; in Privacy &amp; Security or run{" "}
                        <code className="type-mono rounded bg-[#f6f6f3] px-1.5 py-0.5 text-[12px] text-[#050505]">
                          xattr -cr /Applications/TailKitty.app
                        </code>
                        .
                      </>
                    )}
                  </li>
                </ol>
                <div className="pt-1">
                  <div className="mb-1.5 flex items-center justify-between">
                    <span className="text-[12px] font-bold text-[#050505]">
                      SHA-256 (TailKitty-macos-universal.sha256)
                    </span>
                    <button
                      type="button"
                      onClick={() => copyText("sha", SHA256_CHECKSUMS)}
                      className="inline-flex items-center gap-1 rounded-full bg-[#f6f6f3] px-2.5 py-1 text-[12px] font-bold text-[#050505] hover:bg-[#dcdcd9] cursor-pointer"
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
                  <pre className="type-mono overflow-x-auto rounded-[12px] bg-[#f6f6f3] p-3 text-[11px] leading-[1.5] text-[#4c4c4a]">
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
                  <span className="type-mono text-[12px]">822 KB (1.60 MB .exe) · x86_64 MSVC · PerMonitorV2</span>
                </div>

                {/* Primary & Secondary Real Windows x64 Installer Download Buttons */}
                <div className="space-y-2 pt-0.5">
                  <a
                    href={downloadHref("TailKitty-windows-x64.zip")}
                    download="TailKitty-windows-x64.zip"
                    className="pill-nav pill-ink flex h-[50px] w-full items-center justify-center gap-2 rounded-[25px] text-[15px]"
                  >
                    <Download className="h-4 w-4" aria-hidden="true" />
                    <span>
                      {zh
                        ? "下载 Windows 10/11 安装包 (.zip · 822 KB)"
                        : "Download Windows 10/11 (.zip · 822 KB)"}
                    </span>
                  </a>

                  <div className="grid grid-cols-1 gap-2 sm:grid-cols-2">
                    <a
                      href={downloadHref("TailKitty.exe")}
                      download="TailKitty.exe"
                      className="inline-flex h-[40px] items-center justify-center gap-1.5 rounded-full bg-[#f6f6f3] px-3.5 text-[13px] font-bold text-[#050505] transition-colors hover:bg-[#dcdcd9]"
                    >
                      <Download className="h-3.5 w-3.5" aria-hidden="true" />
                      <span>
                        {zh
                          ? "下载单文件 TailKitty.exe (1.60 MB)"
                          : "Download standalone TailKitty.exe (1.60 MB)"}
                      </span>
                    </a>
                    <a
                      href={downloadHref("TailKitty-windows-x64.sha256")}
                      download="TailKitty-windows-x64.sha256"
                      className="inline-flex h-[40px] items-center justify-center gap-1.5 rounded-full bg-[#f6f6f3] px-3.5 text-[13px] font-bold text-[#050505] transition-colors hover:bg-[#dcdcd9]"
                    >
                      <Download className="h-3.5 w-3.5" aria-hidden="true" />
                      <span>
                        {zh ? "下载 .sha256 校验文件" : "Download .sha256 file"}
                      </span>
                    </a>
                  </div>
                </div>

                <ol className="list-decimal space-y-1.5 pl-5 leading-[1.5]">
                  <li>
                    {zh
                      ? "解压 TailKitty-windows-x64.zip（或直接保存单文件 TailKitty.exe），双击即可启动，零运行时依赖（基于 Windows 10/11 内置 UCRT）。"
                      : "Extract TailKitty-windows-x64.zip (or save standalone TailKitty.exe) and double-click to launch — zero extra runtime needed on Windows 10/11."}
                  </li>
                  <li>
                    {zh
                      ? "在右下角系统托盘点击猫头图标即可切换黑猫/橘猫/奶牛猫、调节三级音量与打开原生偏好设置（内置 Common Controls v6 与 PerMonitorV2 高分屏清单）。"
                      : "Click the system tray cat icon to switch cats, tune 3-tier volumes in 1% steps, or open native preferences (PerMonitorV2 DPI aware)."}
                  </li>
                  <li>
                    {zh
                      ? "首次运行未数字签名的本地构建若遇 Windows SmartScreen 提示，点击「更多信息 → 仍要运行」即可。"
                      : "If Windows SmartScreen prompts on first launch of this unsigned build, click “More info → Run anyway”."}
                  </li>
                </ol>

                <div className="pt-1">
                  <div className="mb-1.5 flex items-center justify-between">
                    <span className="text-[12px] font-bold text-[#050505]">
                      SHA-256 (TailKitty-windows-x64.sha256)
                    </span>
                    <button
                      type="button"
                      onClick={() => copyText("win-sha", WIN_SHA256_CHECKSUMS)}
                      className="inline-flex items-center gap-1 rounded-full bg-[#f6f6f3] px-2.5 py-1 text-[12px] font-bold text-[#050505] hover:bg-[#dcdcd9] cursor-pointer"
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
                  <pre className="type-mono overflow-x-auto rounded-[12px] bg-[#f6f6f3] p-3 text-[11px] leading-[1.5] text-[#4c4c4a]">
                    <code>{WIN_SHA256_CHECKSUMS}</code>
                  </pre>
                </div>
              </div>
            )}

            {installTab === "src" && (
              <div className="space-y-3 rounded-[20px] bg-[#eaeaea] p-4 text-[14px] text-[#4c4c4a]">
                <div className="flex items-center justify-between">
                  <span className="font-bold text-[#050505]">
                    {zh ? "Cargo 本地编译与通用打包" : "Cargo build & universal packaging"}
                  </span>
                  <button
                    type="button"
                    onClick={() => copyText("src", zh ? SOURCE_CMD_ZH : SOURCE_CMD_EN)}
                    className="inline-flex items-center gap-1 rounded-full bg-[#f6f6f3] px-2.5 py-1 text-[12px] font-bold text-[#050505] hover:bg-[#dcdcd9] cursor-pointer"
                  >
                    {copiedKey === "src" ? (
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
                  <code>{zh ? SOURCE_CMD_ZH : SOURCE_CMD_EN}</code>
                </pre>
              </div>
            )}
          </div>
        </div>
      </dialog>
    </div>
  );
}
