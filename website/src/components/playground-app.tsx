"use client";

import * as React from "react";
import Link from "next/link";
import { CatCanvas } from "@/components/cat-canvas";
import { useLocale } from "@/components/locale-provider";
import { GitHubLogo, TailKittyBrandMark } from "@/components/site-brand-mark";
import { SpriteStripRow } from "@/components/sprite-strip-row";
import { audioSynth } from "@/lib/audio-synth";
import {
  actionToIdx,
  blitWasmRgbaToCanvas,
  getLoadedPawWasm,
  hexToRgbU32,
  idxToAction,
  loadPawWasm,
  speciesToIdx,
  type ActionTriggerId,
  type PawWasmExports,
} from "@/lib/paw-wasm";
import {
  CLIPS_CATALOG,
  GITHUB_REPO_URL,
  SPECIES_CATALOG,
  type ClipId,
  type Direction8,
  type SpeciesId,
} from "@/lib/tailkitty-data";

const DOCK_MOVES: {
  id: ActionTriggerId;
  previewClip: ClipId;
  previewPhase: number;
  en: string;
  zh: string;
}[] = [
  { id: "move", previewClip: "walk", previewPhase: 0.22, en: "Move", zh: "移动" },
  { id: "left-click", previewClip: "left-paw", previewPhase: 0.44, en: "Left click", zh: "左键拍击" },
  { id: "right-click", previewClip: "right-paw", previewPhase: 0.44, en: "Right click", zh: "右键拍击" },
  { id: "middle-click", previewClip: "both-paws", previewPhase: 0.46, en: "Middle click", zh: "中键扑击" },
  { id: "drag-yarn", previewClip: "stretch", previewPhase: 0.42, en: "Drag yarn", zh: "拖毛线球" },
  { id: "load", previewClip: "loading", previewPhase: 0.28, en: "Load", zh: "专注等待" },
  { id: "scroll", previewClip: "roll", previewPhase: 0.35, en: "Scroll", zh: "滚轮翻滚" },
  { id: "volume", previewClip: "meow", previewPhase: 0.45, en: "Volume", zh: "喵叫音量" },
  { id: "shake-gently", previewClip: "purr-and-turn", previewPhase: 0.38, en: "Shake gently", zh: "轻晃呼噜" },
  { id: "shake-hard", previewClip: "spin-and-fall", previewPhase: 0.56, en: "Shake hard", zh: "猛晃转晕" },
  { id: "rest", previewClip: "sleep", previewPhase: 0.4, en: "Rest", zh: "闲置打盹" },
];

const RING_DIRECTIONS: {
  dir: Direction8;
  angleDeg: number;
  labelEn: string;
  labelZh: string;
}[] = [
  { dir: "right", angleDeg: 0, labelEn: "Facing right", labelZh: "朝右" },
  { dir: "down-right", angleDeg: 45, labelEn: "Facing down-right", labelZh: "朝右下" },
  { dir: "down", angleDeg: 90, labelEn: "Facing down", labelZh: "朝下" },
  { dir: "down-left", angleDeg: 135, labelEn: "Facing down-left", labelZh: "朝左下" },
  { dir: "left", angleDeg: 180, labelEn: "Facing left", labelZh: "朝左" },
  { dir: "up-left", angleDeg: 225, labelEn: "Facing up-left", labelZh: "朝左上" },
  { dir: "up", angleDeg: 270, labelEn: "Facing up", labelZh: "朝上" },
  { dir: "up-right", angleDeg: 315, labelEn: "Facing up-right", labelZh: "朝右上" },
];

const DIRS_PAD: {
  dir: Direction8 | "center";
  labelEn: string;
  labelZh: string;
  rotDeg?: number;
}[] = [
  { dir: "up-left", labelEn: "Facing up-left", labelZh: "朝左上", rotDeg: -135 },
  { dir: "up", labelEn: "Facing up", labelZh: "朝上", rotDeg: -90 },
  { dir: "up-right", labelEn: "Facing up-right", labelZh: "朝右上", rotDeg: -45 },
  { dir: "left", labelEn: "Facing left", labelZh: "朝左", rotDeg: 180 },
  { dir: "center", labelEn: "Center", labelZh: "中心" },
  { dir: "right", labelEn: "Facing right", labelZh: "朝右", rotDeg: 0 },
  { dir: "down-left", labelEn: "Facing down-left", labelZh: "朝左下", rotDeg: 135 },
  { dir: "down", labelEn: "Facing down", labelZh: "朝下", rotDeg: 90 },
  { dir: "down-right", labelEn: "Facing down-right", labelZh: "朝右下", rotDeg: 45 },
];

const FINDER_TAGS = [
  { name: "Red", zh: "红色标签", color: "#ff5147" },
  { name: "Orange", zh: "橙色标签", color: "#ff9f0a" },
  { name: "Yellow", zh: "黄色标签", color: "#ffd60a" },
  { name: "Green", zh: "绿色标签", color: "#30d158" },
  { name: "Blue", zh: "蓝色标签", color: "#0a84ff" },
  { name: "Purple", zh: "紫色标签", color: "#bf5af2" },
  { name: "Gray", zh: "灰色标签", color: "#8e8e93" },
];

function angleToDirection8(dx: number, dy: number): Direction8 {
  const rad = Math.atan2(dy, dx);
  const oct = Math.round(rad / (Math.PI / 4));
  switch (oct) {
    case 0:
      return "right";
    case 1:
      return "down-right";
    case 2:
      return "down";
    case 3:
      return "down-left";
    case 4:
    case -4:
      return "left";
    case -3:
      return "up-left";
    case -2:
      return "up";
    case -1:
      return "up-right";
    default:
      return "left";
  }
}

export function PlaygroundApp() {
  const { locale, toggleLocale } = useLocale();
  const zh = locale === "zh";

  const [view, setView] = React.useState<"play" | "sheet">("play");
  const [speciesId, setSpeciesId] = React.useState<SpeciesId>("orange-cat");
  const [swatchBySpecies, setSwatchBySpecies] = React.useState<
    Record<SpeciesId, string>
  >({
    "black-cat": "black-default",
    "orange-cat": "orange-default",
    "cow-cat": "cow-default",
  });
  const [swatchPopoverOpen, setSwatchPopoverOpen] =
    React.useState<boolean>(false);

  const [soundOn, setSoundOn] = React.useState<boolean>(true);
  const [volume, setVolume] = React.useState<number>(70);
  const [showVolBar, setShowVolBar] = React.useState<boolean>(false);
  const volTimerRef = React.useRef<number | null>(null);

  const [liveAction, setLiveAction] = React.useState<ActionTriggerId>("load");
  const [hoveredDock, setHoveredDock] = React.useState<ActionTriggerId | null>(
    null,
  );

  // Full-viewport WASM #cat canvas + #over cursor dot (active ONLY in `view === "play"`)
  const catCanvasRef = React.useRef<HTMLCanvasElement | null>(null);
  const cursorDotRef = React.useRef<HTMLDivElement | null>(null);
  const wasmRef = React.useRef<PawWasmExports | null>(null);
  const headerRef = React.useRef<HTMLElement | null>(null);
  const mainPlayRef = React.useRef<HTMLElement | null>(null);
  const movesDockRef = React.useRef<HTMLDivElement | null>(null);

  // Mock macOS desktop file: meow.txt
  const [filePos, setFilePos] = React.useState<{ x: number; y: number } | null>(
    null,
  );
  const [fileName, setFileName] = React.useState<string>("meow.txt");
  const [renamingFile, setRenamingFile] = React.useState<boolean>(false);
  const [fileTagColor, setFileTagColor] = React.useState<string | null>(null);
  const [fileSelected, setFileSelected] = React.useState<boolean>(false);
  const [fileDragging, setFileDragging] = React.useState<boolean>(false);
  const [finderMenu, setFinderMenu] = React.useState<{
    x: number;
    y: number;
  } | null>(null);
  const [textEditOpen, setTextEditOpen] = React.useState<boolean>(false);

  const fileDragState = React.useRef<{
    active: boolean;
    pointerId: number;
    startedGrab: boolean;
    startClientX: number;
    startClientY: number;
    originX: number;
    originY: number;
  }>({
    active: false,
    pointerId: -1,
    startedGrab: false,
    startClientX: 0,
    startClientY: 0,
    originX: 0,
    originY: 0,
  });

  // Sprite Sheet (#sheet) state — Walk & Left facing default matching reference
  const [sheetClip, setSheetClip] = React.useState<ClipId>("walk");
  const [sheetDir, setSheetDir] = React.useState<Direction8>("left");
  const [sheetSpeed, setSheetSpeed] = React.useState<number>(1);
  const [sheetPlaying, setSheetPlaying] = React.useState<boolean>(true);
  const [sheetFrame, setSheetFrame] = React.useState<number>(0);
  const [showBones, setShowBones] = React.useState<boolean>(false);
  const sheetStageRef = React.useRef<HTMLDivElement | null>(null);
  const rotatingStageRef = React.useRef<boolean>(false);

  // Sync URL hash (`#sheet` <-> `/playground`) including Browser Back / Forward (`popstate`)
  React.useEffect(() => {
    const syncHash = () => {
      setView(window.location.hash === "#sheet" ? "sheet" : "play");
    };
    syncHash();
    window.addEventListener("hashchange", syncHash);
    window.addEventListener("popstate", syncHash);
    return () => {
      window.removeEventListener("hashchange", syncHash);
      window.removeEventListener("popstate", syncHash);
    };
  }, []);

  // Sync scrollbar-gutter & custom dot cursor ONLY when in interactive `#view-play`!
  // On `#sheet`, restore normal system pointer and pause the overlay companion cat so it never blocks controls.
  React.useEffect(() => {
    const isPlay = view === "play";
    document.documentElement.classList.toggle("playground-play-lock", isPlay);

    const fine = window.matchMedia("(any-pointer: fine)").matches;
    document.documentElement.classList.toggle(
      "playground-live",
      isPlay && fine,
    );

    if (!isPlay && cursorDotRef.current) {
      cursorDotRef.current.style.opacity = "0";
    }

    return () => {
      document.documentElement.classList.remove("playground-play-lock");
      document.documentElement.classList.remove("playground-live");
    };
  }, [view]);

  // Re-measure live header & bottom dock stage insets whenever entering `play` view
  // (includes 96px top clearance above paw baseline so pointed ears never clip at y=0,
  // and 64px side clearance so raised tails never clip at x=0 / x=width).
  React.useEffect(() => {
    if (view !== "play") return;
    const wasm = wasmRef.current;
    if (!wasm) return;
    const headerBottom =
      headerRef.current?.getBoundingClientRect().bottom ??
      (window.innerWidth < 1024 ? 124 : 74);
    const dockHeight =
      movesDockRef.current?.getBoundingClientRect().height ?? 126;
    wasm.pg_set_stage_insets(
      Math.max(118, Math.round(headerBottom + 52)),
      64,
      Math.max(132, Math.round(dockHeight + 24)),
      64,
    );
  }, [view]);

  // Position meow.txt cleanly inside `<main>` on initial mount & clamp on resize
  React.useEffect(() => {
    const clampPos = () => {
      const w = window.innerWidth;
      setFilePos((prev) => {
        if (!prev) {
          return {
            x: Math.max(16, w - (w < 640 ? 108 : 136)),
            y: 12,
          };
        }
        return {
          x: Math.min(Math.max(12, prev.x), Math.max(12, w - 104)),
          y: Math.max(8, prev.y),
        };
      });
    };
    clampPos();
    window.addEventListener("resize", clampPos);
    return () => window.removeEventListener("resize", clampPos);
  }, []);

  const armVolumeAutoClose = React.useCallback((delayMs = 1850) => {
    if (volTimerRef.current) {
      window.clearTimeout(volTimerRef.current);
    }
    volTimerRef.current = window.setTimeout(() => {
      setShowVolBar(false);
    }, delayMs);
  }, []);

  React.useEffect(() => {
    return () => {
      if (volTimerRef.current) window.clearTimeout(volTimerRef.current);
    };
  }, []);

  const switchView = (next: "play" | "sheet") => {
    if (next === view) return;
    setView(next);
    setFinderMenu(null);
    setSwatchPopoverOpen(false);
    if (typeof window !== "undefined") {
      const targetUrl = next === "sheet" ? "/playground#sheet" : "/playground";
      window.history.pushState(null, "", targetUrl);
    }
  };

  const currentSpecies = React.useMemo(
    () =>
      SPECIES_CATALOG.find((s) => s.id === speciesId) ?? SPECIES_CATALOG[1],
    [speciesId],
  );
  const currentSwatch = React.useMemo(
    () =>
      currentSpecies.swatches.find(
        (sw) => sw.id === swatchBySpecies[currentSpecies.id],
      ) ?? currentSpecies.swatches[0],
    [currentSpecies, swatchBySpecies],
  );

  const primaryOverride = currentSwatch.id.endsWith("-default")
    ? null
    : currentSwatch.primary;
  const eyeOverride = currentSwatch.id.endsWith("-default")
    ? null
    : currentSwatch.eye;

  const soundCfgRef = React.useRef({ soundOn, volume, speciesId });
  soundCfgRef.current = { soundOn, volume, speciesId };
  const viewRef = React.useRef(view);
  viewRef.current = view;
  const appearanceRef = React.useRef({
    speciesId,
    primaryOverride,
    eyeOverride,
  });
  appearanceRef.current = { speciesId, primaryOverride, eyeOverride };

  // Sync appearance into Rust WASM engine
  React.useEffect(() => {
    const wasm = wasmRef.current;
    if (!wasm) return;
    wasm.pg_set_appearance(
      speciesToIdx(speciesId),
      hexToRgbU32(primaryOverride),
      hexToRgbU32(eyeOverride),
      1.0,
      0,
    );
  }, [speciesId, primaryOverride, eyeOverride]);

  // Close Finder menu & swatch popover on outside pointerdown
  React.useEffect(() => {
    if (!finderMenu && !swatchPopoverOpen) return;
    const onDown = () => {
      setFinderMenu(null);
      setSwatchPopoverOpen(false);
    };
    window.addEventListener("pointerdown", onDown);
    return () => window.removeEventListener("pointerdown", onDown);
  }, [finderMenu, swatchPopoverOpen]);

  // Mount full-viewport `#cat` WASM engine + global pointer/wheel tracking
  // ALL DOM listeners are registered & cleaned up synchronously in `useEffect` (zero leaks!)
  React.useEffect(() => {
    const canvas = catCanvasRef.current;
    if (!canvas) return;
    const ctx = canvas.getContext("2d");
    if (!ctx) return;

    let cancelled = false;
    let rafId = 0;

    const isInteractiveUiTarget = (target: EventTarget | null): boolean => {
      if (!(target instanceof Element)) return false;
      return Boolean(
        target.closest(
          "header, nav, button, a, input, [role='menu'], [role='dialog'], [data-ui-chrome='true']",
        ),
      );
    };

    const updateCursorDot = (x: number, y: number, overYarn: boolean) => {
      const dot = cursorDotRef.current;
      if (!dot) return;
      if (viewRef.current !== "play") {
        dot.style.opacity = "0";
        return;
      }
      dot.style.opacity = "1";
      dot.style.transform = `translate3d(${x - (overYarn ? 8 : 6)}px, ${y - (overYarn ? 8 : 6)}px, 0)`;
      dot.style.width = overYarn ? "16px" : "12px";
      dot.style.height = overYarn ? "16px" : "12px";
      dot.style.backgroundColor = overYarn
        ? "#e9b53a"
        : "rgba(76, 76, 74, 0.85)";
    };

    const syncStageInsets = (wasm: PawWasmExports) => {
      const headerBottom =
        headerRef.current?.getBoundingClientRect().bottom ??
        (window.innerWidth < 1024 ? 124 : 74);
      const dockHeight =
        movesDockRef.current?.getBoundingClientRect().height ?? 126;
      wasm.pg_set_stage_insets(
        Math.max(118, Math.round(headerBottom + 52)),
        64,
        Math.max(132, Math.round(dockHeight + 24)),
        64,
      );
    };

    const syncViewport = () => {
      const wasm = wasmRef.current;
      if (!wasm) return;
      const w = window.innerWidth;
      const h = window.innerHeight;
      const dpr = Math.min(window.devicePixelRatio || 1, 2);
      syncStageInsets(wasm);
      wasm.pg_resize(w, h, dpr, performance.now());
      canvas.style.width = `${w}px`;
      canvas.style.height = `${h}px`;
      canvas.width = wasm.pg_pixel_width();
      canvas.height = wasm.pg_pixel_height();
    };

    const onPointerMove = (e: PointerEvent) => {
      if (viewRef.current !== "play") return;
      const wasm = wasmRef.current;
      if (!wasm) return;
      const overUi = isInteractiveUiTarget(e.target);
      const overYarn =
        !overUi && wasm.pg_hit_test_yarn(e.clientX, e.clientY) === 1;

      if (e.pointerType === "mouse") {
        updateCursorDot(e.clientX, e.clientY, overYarn);
      }

      if (fileDragState.current.active) {
        return;
      }

      wasm.pg_pointer_move(e.clientX, e.clientY, performance.now());
    };

    const onPointerDown = (e: PointerEvent) => {
      if (viewRef.current !== "play") return;
      const wasm = wasmRef.current;
      if (!wasm) return;

      if (isInteractiveUiTarget(e.target)) {
        if (e.pointerType === "mouse") {
          updateCursorDot(e.clientX, e.clientY, false);
        }
        return;
      }

      e.preventDefault();
      if (e.pointerType === "mouse") {
        updateCursorDot(
          e.clientX,
          e.clientY,
          wasm.pg_hit_test_yarn(e.clientX, e.clientY) === 1,
        );
      }
      setFileSelected(false);
      setRenamingFile(false);
      setFinderMenu(null);
      setSwatchPopoverOpen(false);

      wasm.pg_pointer_down(e.button, e.clientX, e.clientY, performance.now());
    };

    const finishPointerGesture = () => {
      wasmRef.current?.pg_pointer_up(performance.now());
    };

    const onWheel = (e: WheelEvent) => {
      if (viewRef.current !== "play") return;
      if (isInteractiveUiTarget(e.target)) return;
      wasmRef.current?.pg_scroll(e.deltaY, performance.now());
    };

    const onContextMenu = (e: MouseEvent) => {
      if (viewRef.current === "play" && !isInteractiveUiTarget(e.target)) {
        e.preventDefault();
      }
    };

    let lastNow = performance.now();
    let lastActionIdx = -1;

    const renderFrame = (wasm: PawWasmExports, now: number, dt: number) => {
      const ptr = wasm.pg_step_and_render(dt, now, 1);
      const pw = wasm.pg_pixel_width();
      const ph = wasm.pg_pixel_height();
      if (canvas.width !== pw || canvas.height !== ph) {
        canvas.width = pw;
        canvas.height = ph;
      }
      blitWasmRgbaToCanvas(ctx, wasm.memory, ptr, pw, ph);

      const actIdx = wasm.pg_live_action_id(now);
      if (actIdx !== lastActionIdx) {
        lastActionIdx = actIdx;
        setLiveAction(idxToAction(actIdx));
      }

      let evCode = wasm.pg_pop_sound_event();
      while (evCode >= 0) {
        const cfg = soundCfgRef.current;
        if (cfg.soundOn && cfg.volume > 0) {
          audioSynth.playEventCode(
            evCode,
            cfg.volume / 100,
            cfg.speciesId,
            false,
          );
        }
        evCode = wasm.pg_pop_sound_event();
      }
    };

    const tick = () => {
      if (cancelled) return;
      const wasm = wasmRef.current;
      const now = performance.now();
      const dt = Math.min(0.05, Math.max(0.001, (now - lastNow) / 1000));
      lastNow = now;

      // Skip full-screen Retina simulation & pixel blit when inspecting `#sheet`!
      if (wasm && viewRef.current === "play" && !document.hidden) {
        renderFrame(wasm, now, dt);
      }

      if (!document.hidden) {
        rafId = requestAnimationFrame(tick);
      }
    };

    const onVis = () => {
      if (cancelled) return;
      if (document.hidden) {
        if (rafId) {
          cancelAnimationFrame(rafId);
          rafId = 0;
        }
      } else if (!rafId && wasmRef.current) {
        lastNow = performance.now();
        rafId = requestAnimationFrame(tick);
      }
    };

    window.addEventListener("resize", syncViewport);
    window.addEventListener("pointermove", onPointerMove, { passive: true });
    window.addEventListener("pointerdown", onPointerDown);
    window.addEventListener("pointerup", finishPointerGesture);
    window.addEventListener("pointercancel", finishPointerGesture);
    window.addEventListener("blur", finishPointerGesture);
    window.addEventListener("wheel", onWheel, { passive: true });
    window.addEventListener("contextmenu", onContextMenu);
    document.addEventListener("visibilitychange", onVis);

    const bootWasm = (wasm: PawWasmExports) => {
      if (cancelled) return;
      wasmRef.current = wasm;
      const app = appearanceRef.current;
      wasm.pg_set_appearance(
        speciesToIdx(app.speciesId),
        hexToRgbU32(app.primaryOverride),
        hexToRgbU32(app.eyeOverride),
        1.0,
        0,
      );

      const initW = window.innerWidth;
      const initH = window.innerHeight;
      const initDpr = Math.min(window.devicePixelRatio || 1, 2);
      const initNow = performance.now();
      syncStageInsets(wasm);
      wasm.pg_init(initW, initH, initDpr, initNow);
      canvas.style.width = `${initW}px`;
      canvas.style.height = `${initH}px`;
      canvas.width = wasm.pg_pixel_width();
      canvas.height = wasm.pg_pixel_height();

      lastNow = initNow;
      if (viewRef.current === "play") {
        renderFrame(wasm, initNow, 0.016);
      }
      rafId = requestAnimationFrame(tick);
    };

    const cached = getLoadedPawWasm();
    if (cached) {
      bootWasm(cached);
    } else {
      loadPawWasm()
        .then(bootWasm)
        .catch(() => {});
    }

    return () => {
      cancelled = true;
      if (rafId) cancelAnimationFrame(rafId);
      window.removeEventListener("resize", syncViewport);
      window.removeEventListener("pointermove", onPointerMove);
      window.removeEventListener("pointerdown", onPointerDown);
      window.removeEventListener("pointerup", finishPointerGesture);
      window.removeEventListener("pointercancel", finishPointerGesture);
      window.removeEventListener("blur", finishPointerGesture);
      window.removeEventListener("wheel", onWheel);
      window.removeEventListener("contextmenu", onContextMenu);
      document.removeEventListener("visibilitychange", onVis);
    };
  }, []);

  const handleDockClick = (
    action: ActionTriggerId,
    btnEl: HTMLButtonElement,
  ) => {
    const rect = btnEl.getBoundingClientRect();
    const anchorX = rect.left + rect.width * 0.5;
    const anchorY = rect.top + 36;
    wasmRef.current?.pg_trigger_dock_action(
      actionToIdx(action),
      anchorX,
      anchorY,
      performance.now(),
    );
    setLiveAction(action);

    if (action === "volume") {
      setShowVolBar(true);
      armVolumeAutoClose(2200);
    }
  };

  // Element-level PointerCapture drag for `meow.txt` — works reliably on mouse, touch & automation!
  const handleFilePointerDown = (e: React.PointerEvent<HTMLDivElement>) => {
    if (e.button !== 0) return;
    if (e.target instanceof HTMLInputElement) return;
    e.preventDefault();
    e.stopPropagation();
    setFileSelected(true);
    setFinderMenu(null);
    setSwatchPopoverOpen(false);

    const cur = filePos ?? { x: Math.max(16, window.innerWidth - 136), y: 12 };
    try {
      e.currentTarget.setPointerCapture(e.pointerId);
    } catch {
      // ignore synthetic events without active pointerId
    }
    fileDragState.current = {
      active: true,
      pointerId: e.pointerId,
      startedGrab: false,
      startClientX: e.clientX,
      startClientY: e.clientY,
      originX: cur.x,
      originY: cur.y,
    };
  };

  const handleFilePointerMove = (e: React.PointerEvent<HTMLDivElement>) => {
    const fd = fileDragState.current;
    if (!fd.active) return;
    e.preventDefault();

    if (cursorDotRef.current && e.pointerType === "mouse") {
      cursorDotRef.current.style.opacity = "1";
      cursorDotRef.current.style.transform = `translate3d(${e.clientX - 6}px, ${e.clientY - 6}px, 0)`;
    }

    const dx = e.clientX - fd.startClientX;
    const dy = e.clientY - fd.startClientY;
    if (!fd.startedGrab && Math.hypot(dx, dy) < 3) {
      return;
    }

    const mainTop =
      mainPlayRef.current?.getBoundingClientRect().top ?? 72;
    const maxX = Math.max(12, window.innerWidth - 96);
    const maxY = Math.max(8, window.innerHeight - mainTop - 136);
    const nx = Math.min(maxX, Math.max(12, fd.originX + dx));
    const ny = Math.min(maxY, Math.max(8, fd.originY + dy));

    setFilePos({ x: nx, y: ny });

    const grabX = nx + 46;
    const grabY = ny + mainTop + 44;
    if (!fd.startedGrab) {
      fd.startedGrab = true;
      setFileDragging(true);
      wasmRef.current?.pg_file_drag_start(grabX, grabY, performance.now());
    } else {
      wasmRef.current?.pg_file_drag_move(grabX, grabY, performance.now());
    }
  };

  const endFilePointerDrag = (e: React.PointerEvent<HTMLDivElement>) => {
    const fd = fileDragState.current;
    if (!fd.active) return;
    try {
      if (e.currentTarget.hasPointerCapture(fd.pointerId)) {
        e.currentTarget.releasePointerCapture(fd.pointerId);
      }
    } catch {
      // ignore
    }
    fd.active = false;
    if (fd.startedGrab) {
      fd.startedGrab = false;
      setFileDragging(false);
      wasmRef.current?.pg_file_drag_end();
    }
  };

  // #sheet stage drag-to-rotate direction handler
  const updateSheetDirFromPointer = (clientX: number, clientY: number) => {
    const el = sheetStageRef.current;
    if (!el) return;
    const rect = el.getBoundingClientRect();
    const cx = rect.left + rect.width * 0.5;
    const cy = rect.top + rect.height * 0.65;
    const dx = clientX - cx;
    const dy = clientY - cy;
    if (Math.hypot(dx, dy) > 8) {
      setSheetDir(angleToDirection8(dx, dy));
    }
  };

  const sheetMeta =
    CLIPS_CATALOG.find((c) => c.id === sheetClip) ?? CLIPS_CATALOG[1];
  const sheetPhase =
    sheetMeta.frames > 0
      ? (sheetFrame % sheetMeta.frames) / sheetMeta.frames
      : 0;

  const handleStagePhaseTick = React.useCallback(
    (p: number) => {
      const nextF = Math.min(
        sheetMeta.frames - 1,
        Math.max(0, Math.floor(p * sheetMeta.frames)),
      );
      setSheetFrame((prev) => (prev === nextF ? prev : nextF));
    },
    [sheetMeta.frames],
  );

  const handleSelectStripFrame = React.useCallback(
    (clipId: ClipId, frameIndex: number) => {
      setSheetClip(clipId);
      setSheetPlaying(false);
      setSheetFrame(frameIndex);
    },
    [],
  );

  const handleSelectStripTitle = React.useCallback((clipId: ClipId) => {
    setSheetClip(clipId);
    setSheetFrame(0);
    setSheetPlaying(true);
  }, []);

  return (
    <div
      className={`relative bg-[#eaeaea] text-[#050505] select-none ${
        view === "play"
          ? "flex h-dvh w-full flex-col overflow-hidden"
          : "min-h-dvh w-full overflow-x-clip"
      }`}
    >
      {/* Fixed Full-Viewport Real Rust WASM Pet + Yarn Canvas — active ONLY on `play` view! */}
      <canvas
        ref={catCanvasRef}
        aria-hidden="true"
        className={`pointer-events-none fixed inset-0 z-20 ${
          view === "play" ? "block" : "hidden"
        }`}
      />

      {/* Fixed Full-Viewport Cursor Dot — active ONLY on `play` view! */}
      <div
        ref={cursorDotRef}
        aria-hidden="true"
        style={{ opacity: 0 }}
        className={`pointer-events-none fixed top-0 left-0 z-50 h-3 w-3 rounded-full bg-[#4c4c4a]/85 ring-2 ring-white/90 transition-opacity duration-100 ${
          view === "play" ? "hidden md:block" : "hidden"
        }`}
      />

      {/* =================================================================== */}
      {/* RESPONSIVE TOP BAR (`header`, single row on lg+, clean 2-row < lg)  */}
      {/* =================================================================== */}
      <header
        ref={headerRef}
        data-ui-chrome="true"
        className="relative z-30 w-full shrink-0 px-3 pt-2.5 pb-1.5 sm:px-6 lg:py-0"
      >
        <div className="flex min-h-[52px] w-full items-center justify-between gap-2 lg:h-[72px]">
          <h1 className="m-0 shrink-0 text-[20px] font-bold">
            <Link href="/" className="inline-flex min-h-[44px] items-center">
              <span className="sm:hidden">
                <TailKittyBrandMark compact />
              </span>
              <span className="hidden sm:inline-flex">
                <TailKittyBrandMark />
              </span>
            </Link>
          </h1>

          <nav
            aria-label={zh ? "沙盒顶部控制栏" : "Playground controls"}
            className="ml-auto flex shrink-0 items-center gap-1 sm:gap-2"
          >
            <Link
              href="/?download=mac"
              className="inline-flex h-[40px] shrink-0 items-center justify-center rounded-full bg-[#e9b53a] px-3 text-[13px] font-bold whitespace-nowrap text-[#050505] transition-colors hover:bg-[#dfa92c] sm:h-[44px] sm:px-4 sm:text-[15px]"
            >
              {zh ? "获取应用" : "Get app"}
            </Link>

            <button
              type="button"
              aria-current={view === "sheet" ? "page" : undefined}
              onClick={() => switchView(view === "sheet" ? "play" : "sheet")}
              className={`inline-flex h-[40px] shrink-0 items-center justify-center rounded-full px-3 text-[13px] whitespace-nowrap transition-colors sm:h-[44px] sm:px-4 sm:text-[15px] ${
                view === "sheet"
                  ? "bg-[#f6f6f3] font-bold text-[#050505]"
                  : "bg-transparent font-medium text-[#4c4c4a] hover:bg-[#dcdcd9] hover:text-[#050505]"
              }`}
            >
              {zh ? "骨骼帧表" : "Sprite sheet"}
            </button>

            <button
              type="button"
              onClick={toggleLocale}
              aria-label={zh ? "Switch to English" : "切换为中文"}
              className="inline-flex h-[44px] min-w-[40px] shrink-0 items-center justify-center rounded-full bg-transparent px-2.5 text-[14px] font-bold text-[#4c4c4a] transition-colors hover:bg-[#dcdcd9] hover:text-[#050505]"
            >
              {zh ? "EN" : "中文"}
            </button>

            <a
              href={GITHUB_REPO_URL}
              target="_blank"
              rel="noopener noreferrer"
              aria-label="GitHub (zijian567/TailKitty)"
              title="GitHub · zijian567/TailKitty"
              className="inline-flex h-[44px] w-[44px] shrink-0 items-center justify-center rounded-full text-[#050505] transition-colors hover:bg-[#dcdcd9]"
            >
              <GitHubLogo className="h-5 w-5" />
            </a>

            <button
              type="button"
              id="sound"
              aria-pressed={soundOn}
              aria-label={
                soundOn
                  ? zh
                    ? "静音音效"
                    : "Mute sound"
                  : zh
                    ? "开启音效"
                    : "Unmute sound"
              }
              onClick={() => setSoundOn((s) => !s)}
              className="inline-flex h-[44px] w-[44px] shrink-0 items-center justify-center rounded-full text-[#050505] transition-colors hover:bg-[#dcdcd9]"
            >
              <svg width="22" height="22" viewBox="0 0 24 24" fill="none" aria-hidden="true">
                <path d="M11 5L6 9H2V15H6L11 19V5Z" fill="currentColor" />
                {soundOn && volume > 0 ? (
                  <>
                    <path
                      d="M15.54 8.46C16.47 9.4 17 10.67 17 12C17 13.33 16.47 14.6 15.54 15.54"
                      stroke="currentColor"
                      strokeWidth="2.1"
                      strokeLinecap="round"
                    />
                    <path
                      d="M18.66 5.34C20.45 7.13 21.45 9.52 21.45 12C21.45 14.48 20.45 16.87 18.66 18.66"
                      stroke="currentColor"
                      strokeWidth="2.1"
                      strokeLinecap="round"
                    />
                  </>
                ) : (
                  <path
                    d="M22 9L16 15M16 9L22 15"
                    stroke="currentColor"
                    strokeWidth="2.1"
                    strokeLinecap="round"
                  />
                )}
              </svg>
            </button>

            {/* Desktop (`lg+`) inline `#cats` + Swatch Popover */}
            <div
              id="cats"
              role="group"
              aria-label={zh ? "选择猫咪角色" : "Choose cat"}
              className="ml-1 hidden items-center gap-1.5 lg:flex"
            >
              {SPECIES_CATALOG.map((sp) => {
                const active = sp.id === speciesId;
                const sw =
                  sp.swatches.find((item) => item.id === swatchBySpecies[sp.id]) ??
                  sp.swatches[0];
                return (
                  <button
                    key={sp.id}
                    type="button"
                    aria-label={zh ? sp.nameZh : sp.nameEn}
                    aria-pressed={active}
                    onClick={() => {
                      setSpeciesId(sp.id);
                      if (soundOn && volume > 0) {
                        audioSynth.play("meow", volume / 100, sp.id, true);
                      }
                    }}
                    className={`flex h-[44px] w-[44px] items-center justify-center rounded-full transition-transform hover:scale-105 ${
                      active
                        ? "bg-[#f6f6f3] ring-[2.5px] ring-[#e9b53a]"
                        : "bg-transparent hover:bg-[#dcdcd9]"
                    }`}
                  >
                    <CatCanvas
                      speciesId={sp.id}
                      primaryColor={sw.id.endsWith("-default") ? null : sw.primary}
                      eyeColor={sw.id.endsWith("-default") ? null : sw.eye}
                      clip="idle"
                      fixedPhase={0.15}
                      scale={0.42}
                      width={42}
                      height={42}
                      ariaLabel={zh ? sp.nameZh : sp.nameEn}
                    />
                  </button>
                );
              })}

              <div className="relative">
                <button
                  type="button"
                  aria-label={zh ? "切换毛色色卡" : "Choose coat swatch"}
                  aria-expanded={swatchPopoverOpen}
                  onClick={(e) => {
                    e.stopPropagation();
                    setSwatchPopoverOpen((v) => !v);
                  }}
                  className="flex h-[44px] w-[44px] items-center justify-center rounded-full transition-transform hover:scale-105"
                >
                  <span
                    className="flex h-[34px] w-[34px] items-center justify-center rounded-full border-2 border-[#f6f6f3] shadow-xs"
                    style={{ backgroundColor: currentSwatch.primary }}
                  >
                    <span
                      className="h-3 w-3 rounded-full border border-white/80"
                      style={{ backgroundColor: currentSwatch.eye }}
                    />
                  </span>
                </button>

                {swatchPopoverOpen && (
                  <div
                    role="menu"
                    onPointerDown={(e) => e.stopPropagation()}
                    className="absolute top-12 right-0 z-40 flex items-center gap-1 rounded-full bg-[#f6f6f3] px-2 py-1.5 shadow-[0_8px_24px_rgba(0,0,0,0.14)]"
                  >
                    {currentSpecies.swatches.map((sw) => {
                      const active = sw.id === currentSwatch.id;
                      return (
                        <button
                          key={sw.id}
                          type="button"
                          role="menuitemradio"
                          aria-checked={active}
                          aria-label={zh ? sw.nameZh : sw.nameEn}
                          title={zh ? sw.nameZh : sw.nameEn}
                          onClick={() => {
                            setSwatchBySpecies((prev) => ({
                              ...prev,
                              [currentSpecies.id]: sw.id,
                            }));
                            setSwatchPopoverOpen(false);
                          }}
                          className="flex h-[40px] w-[40px] items-center justify-center rounded-full"
                        >
                          <span
                            className={`flex h-7 w-7 items-center justify-center rounded-full border border-black/20 ${
                              active ? "ring-2 ring-[#e9b53a] ring-offset-1" : ""
                            }`}
                            style={{ backgroundColor: sw.primary }}
                          >
                            <span
                              className="h-2.5 w-2.5 rounded-full border border-white/80"
                              style={{ backgroundColor: sw.eye }}
                            />
                          </span>
                        </button>
                      );
                    })}
                  </div>
                )}
              </div>
            </div>
          </nav>
        </div>

        {/* Mobile & Tablet (`< lg`) 2nd Row: All 3 Full-Body Mini Cats + All 5 Swatches Fit Cleanly on 375px with Zero Scrollbar! */}
        <div className="mt-1.5 flex items-center justify-between gap-1.5 rounded-full bg-[#f6f6f3]/90 px-2 py-1 lg:hidden">
          <div
            role="group"
            aria-label={zh ? "选择猫咪角色" : "Choose cat"}
            className="flex shrink-0 items-center gap-0.5"
          >
            {SPECIES_CATALOG.map((sp) => {
              const active = sp.id === speciesId;
              const sw =
                sp.swatches.find((item) => item.id === swatchBySpecies[sp.id]) ??
                sp.swatches[0];
              return (
                <button
                  key={sp.id}
                  type="button"
                  aria-label={zh ? sp.nameZh : sp.nameEn}
                  aria-pressed={active}
                  onClick={() => {
                    setSpeciesId(sp.id);
                    if (soundOn && volume > 0) {
                      audioSynth.play("meow", volume / 100, sp.id, true);
                    }
                  }}
                  className={`flex h-[40px] w-[40px] items-center justify-center rounded-full ${
                    active
                      ? "bg-[#eaeaea] ring-2 ring-[#e9b53a]"
                      : "bg-transparent"
                  }`}
                >
                  <CatCanvas
                    speciesId={sp.id}
                    primaryColor={sw.id.endsWith("-default") ? null : sw.primary}
                    eyeColor={sw.id.endsWith("-default") ? null : sw.eye}
                    clip="idle"
                    fixedPhase={0.15}
                    scale={0.4}
                    width={38}
                    height={38}
                    ariaLabel={zh ? sp.nameZh : sp.nameEn}
                  />
                </button>
              );
            })}
          </div>

          <span
            aria-hidden="true"
            className="h-5 w-px shrink-0 bg-[#d4d4d1]"
          />

          <div
            role="group"
            aria-label={zh ? "切换毛色色卡" : "Choose coat swatch"}
            className="strip-scroll flex items-center gap-0.5"
          >
            {currentSpecies.swatches.map((sw) => {
              const active = sw.id === currentSwatch.id;
              return (
                <button
                  key={sw.id}
                  type="button"
                  aria-pressed={active}
                  aria-label={zh ? sw.nameZh : sw.nameEn}
                  onClick={() =>
                    setSwatchBySpecies((prev) => ({
                      ...prev,
                      [currentSpecies.id]: sw.id,
                    }))
                  }
                  className="flex h-[40px] w-[36px] shrink-0 items-center justify-center rounded-full"
                >
                  <span
                    className={`flex h-6.5 w-6.5 items-center justify-center rounded-full border border-black/20 ${
                      active ? "ring-2 ring-[#e9b53a] ring-offset-1" : ""
                    }`}
                    style={{ backgroundColor: sw.primary }}
                  >
                    <span
                      className="h-2.5 w-2.5 rounded-full border border-white/80"
                      style={{ backgroundColor: sw.eye }}
                    />
                  </span>
                </button>
              );
            })}
          </div>
        </div>
      </header>

      {/* =================================================================== */}
      {/* VIEW 1: PLAYGROUND (`#view-play`)                                   */}
      {/* =================================================================== */}
      {view === "play" ? (
        <main ref={mainPlayRef} className="relative min-h-0 flex-1 w-full">
          {/* Dedicated touch-none interactive stage surface (sibling to #moves so #moves can pan-x!) */}
          <div aria-hidden="true" className="absolute inset-0 z-0 touch-none" />

          {/* Top-right Mock macOS Desktop File: meow.txt (`.file`) */}
          {filePos && (
            <div
              data-ui-chrome="true"
              style={{ left: filePos.x, top: filePos.y }}
              onPointerDown={handleFilePointerDown}
              onPointerMove={handleFilePointerMove}
              onPointerUp={endFilePointerDrag}
              onPointerCancel={endFilePointerDrag}
              onDoubleClick={() => setTextEditOpen(true)}
              onContextMenu={(e) => {
                e.preventDefault();
                e.stopPropagation();
                const mainTop =
                  mainPlayRef.current?.getBoundingClientRect().top ?? 72;
                setFileSelected(true);
                setFinderMenu({
                  x: Math.min(window.innerWidth - 216, Math.max(12, e.clientX)),
                  y: Math.min(
                    window.innerHeight - mainTop - 390,
                    Math.max(8, e.clientY - mainTop),
                  ),
                });
                wasmRef.current?.pg_trigger_dock_action(
                  actionToIdx("right-click"),
                  e.clientX,
                  e.clientY,
                  performance.now(),
                );
              }}
              className={`absolute z-10 flex w-[92px] touch-none flex-col items-center gap-1 transition-opacity ${
                fileDragging
                  ? "cursor-grabbing opacity-80"
                  : "cursor-grab opacity-100"
              }`}
            >
              <div
                className={`flex h-[72px] w-[72px] items-center justify-center rounded-[8px] ${
                  fileSelected ? "bg-black/[0.13]" : ""
                }`}
              >
                <svg width="56" height="64" viewBox="0 0 56 64" fill="none" aria-hidden="true">
                  <path
                    d="M6 4C6 1.79 7.79 0 10 0H36L50 14V60C50 62.21 48.21 64 46 64H10C7.79 64 6 62.21 6 60V4Z"
                    fill="#fcfcfa"
                    stroke="#c9c9c5"
                    strokeWidth="1.5"
                  />
                  <path
                    d="M36 0L50 14H40C37.79 14 36 12.21 36 10V0Z"
                    fill="#e6e6e2"
                  />
                  <path
                    d="M15 24H41M15 31H41M15 38H33"
                    stroke="#cfcfcb"
                    strokeWidth="2.2"
                    strokeLinecap="round"
                  />
                  <text
                    x="28"
                    y="54"
                    textAnchor="middle"
                    fill="#8a8a86"
                    fontSize="10"
                    fontWeight="700"
                    fontFamily="system-ui, sans-serif"
                  >
                    TXT
                  </text>
                </svg>
              </div>

              {renamingFile ? (
                <input
                  type="text"
                  value={fileName}
                  autoFocus
                  aria-label={zh ? "重命名文件" : "Rename file"}
                  onChange={(e) => setFileName(e.target.value)}
                  onBlur={() => setRenamingFile(false)}
                  onKeyDown={(e) => {
                    if (e.key === "Enter" || e.key === "Escape") {
                      setRenamingFile(false);
                    }
                  }}
                  className="w-[88px] rounded-[4px] border border-[#0a60d8] bg-white px-1.5 py-0.5 text-center text-[12px] font-medium text-[#050505] outline-none"
                />
              ) : (
                <span
                  className={`inline-flex max-w-full items-center gap-1 rounded-[5px] px-2 py-0.5 text-[12px] font-semibold leading-[1.3] ${
                    fileSelected
                      ? "bg-[#0a60d8] text-white"
                      : "text-[#050505]"
                  }`}
                >
                  {fileTagColor && (
                    <u
                      style={{ backgroundColor: fileTagColor }}
                      className="inline-block h-2 w-2 shrink-0 rounded-full no-underline"
                    />
                  )}
                  <span className="truncate">{fileName || "meow.txt"}</span>
                </span>
              )}
            </div>
          )}

          {/* Full Bilingual 16-Item Frosted macOS Finder Context Menu */}
          {finderMenu && (
            <div
              role="menu"
              data-ui-chrome="true"
              style={{ left: finderMenu.x, top: finderMenu.y }}
              onPointerDown={(e) => e.stopPropagation()}
              className="macos-menu absolute z-40 w-[204px] rounded-[6px] py-1 text-[13px] leading-[1.35] text-[#050505]"
            >
              <button
                type="button"
                role="menuitem"
                onClick={() => {
                  setTextEditOpen(true);
                  setFinderMenu(null);
                }}
                className="flex w-full items-center justify-between px-3 py-1 text-left hover:bg-[#0a60d8] hover:text-white"
              >
                <span>{zh ? "打开" : "Open"}</span>
              </button>
              <button
                type="button"
                role="menuitem"
                onClick={() => {
                  setTextEditOpen(true);
                  setFinderMenu(null);
                }}
                className="flex w-full items-center justify-between px-3 py-1 text-left hover:bg-[#0a60d8] hover:text-white"
              >
                <span>{zh ? "打开方式" : "Open With"}</span>
                <span className="opacity-60">›</span>
              </button>

              <hr className="my-1 border-black/10" />

              <button
                type="button"
                role="menuitem"
                onClick={() => {
                  wasmRef.current?.pg_trigger_dock_action(
                    actionToIdx("shake-hard"),
                    finderMenu.x,
                    finderMenu.y + 72,
                    performance.now(),
                  );
                  setFinderMenu(null);
                }}
                className="flex w-full items-center justify-between px-3 py-1 text-left hover:bg-[#0a60d8] hover:text-white"
              >
                <span>{zh ? "移到废纸篓" : "Move to Trash"}</span>
              </button>

              <hr className="my-1 border-black/10" />

              <button
                type="button"
                role="menuitem"
                onClick={() => {
                  setTextEditOpen(true);
                  setFinderMenu(null);
                }}
                className="flex w-full items-center justify-between px-3 py-1 text-left hover:bg-[#0a60d8] hover:text-white"
              >
                <span>{zh ? "显示简介" : "Get Info"}</span>
              </button>
              <button
                type="button"
                role="menuitem"
                onClick={() => {
                  setRenamingFile(true);
                  setFinderMenu(null);
                }}
                className="flex w-full items-center justify-between px-3 py-1 text-left hover:bg-[#0a60d8] hover:text-white"
              >
                <span>{zh ? "重命名" : "Rename"}</span>
              </button>
              <button
                type="button"
                role="menuitem"
                onClick={() => {
                  wasmRef.current?.pg_trigger_dock_action(
                    actionToIdx("scroll"),
                    finderMenu.x,
                    finderMenu.y + 72,
                    performance.now(),
                  );
                  setFinderMenu(null);
                }}
                className="flex w-full items-center justify-between px-3 py-1 text-left hover:bg-[#0a60d8] hover:text-white"
              >
                <span className="truncate">
                  {zh ? `压缩“${fileName}”` : `Compress “${fileName}”`}
                </span>
              </button>
              <button
                type="button"
                role="menuitem"
                onClick={() => setFinderMenu(null)}
                className="flex w-full items-center justify-between px-3 py-1 text-left hover:bg-[#0a60d8] hover:text-white"
              >
                <span>{zh ? "创建副本" : "Duplicate"}</span>
              </button>
              <button
                type="button"
                role="menuitem"
                onClick={() => setFinderMenu(null)}
                className="flex w-full items-center justify-between px-3 py-1 text-left hover:bg-[#0a60d8] hover:text-white"
              >
                <span>{zh ? "制作替身" : "Make Alias"}</span>
              </button>
              <button
                type="button"
                role="menuitem"
                onClick={() => {
                  setTextEditOpen(true);
                  setFinderMenu(null);
                }}
                className="flex w-full items-center justify-between px-3 py-1 text-left hover:bg-[#0a60d8] hover:text-white"
              >
                <span>{zh ? "快速查看" : "Quick Look"}</span>
              </button>

              <hr className="my-1 border-black/10" />

              <button
                type="button"
                role="menuitem"
                onClick={() => setFinderMenu(null)}
                className="flex w-full items-center justify-between px-3 py-1 text-left hover:bg-[#0a60d8] hover:text-white"
              >
                <span>{zh ? "拷贝" : "Copy"}</span>
              </button>
              <button
                type="button"
                role="menuitem"
                onClick={() => setFinderMenu(null)}
                className="flex w-full items-center justify-between px-3 py-1 text-left hover:bg-[#0a60d8] hover:text-white"
              >
                <span>{zh ? "共享…" : "Share…"}</span>
              </button>

              <hr className="my-1 border-black/10" />

              <div className="flex items-center justify-between px-3 py-1.5">
                {FINDER_TAGS.map((tag) => {
                  const checked = fileTagColor === tag.color;
                  return (
                    <button
                      key={tag.name}
                      type="button"
                      role="menuitemradio"
                      aria-checked={checked}
                      aria-label={zh ? tag.zh : tag.name}
                      onClick={() => {
                        setFileTagColor((prev) =>
                          prev === tag.color ? null : tag.color,
                        );
                        setFinderMenu(null);
                      }}
                      style={{ backgroundColor: tag.color }}
                      className="flex h-4 w-4 items-center justify-center rounded-full border border-black/15 text-[10px] font-bold text-white transition-transform hover:scale-115"
                    >
                      {checked ? "✓" : ""}
                    </button>
                  );
                })}
              </div>
              <button
                type="button"
                role="menuitem"
                onClick={() => setFinderMenu(null)}
                className="flex w-full items-center justify-between px-3 py-1 text-left hover:bg-[#0a60d8] hover:text-white"
              >
                <span>{zh ? "标签…" : "Tags…"}</span>
              </button>

              <hr className="my-1 border-black/10" />

              <button
                type="button"
                role="menuitem"
                onClick={() => {
                  wasmRef.current?.pg_trigger_dock_action(
                    actionToIdx("volume"),
                    finderMenu.x,
                    finderMenu.y + 72,
                    performance.now(),
                  );
                  setFinderMenu(null);
                }}
                className="flex w-full items-center justify-between px-3 py-1 text-left hover:bg-[#0a60d8] hover:text-white"
              >
                <span>{zh ? "快速操作" : "Quick Actions"}</span>
                <span className="opacity-60">›</span>
              </button>
              <button
                type="button"
                role="menuitem"
                onClick={() => setFinderMenu(null)}
                className="flex w-full items-center justify-between px-3 py-1 text-left hover:bg-[#0a60d8] hover:text-white"
              >
                <span>{zh ? "服务" : "Services"}</span>
                <span className="opacity-60">›</span>
              </button>
            </div>
          )}

          {/* Bilingual Fixed macOS TextEdit Window */}
          {textEditOpen && (
            <div
              role="dialog"
              aria-label={fileName || "meow.txt"}
              data-ui-chrome="true"
              className="fixed top-[220px] left-1/2 z-30 h-[220px] w-[min(calc(100%-32px),340px)] -translate-x-1/2 overflow-hidden rounded-[10px] border border-black/15 bg-white shadow-[0_18px_48px_rgba(0,0,0,0.2)]"
            >
              <div className="relative flex h-[32px] items-center border-b border-black/10 bg-gradient-to-b from-[#f0f0f0] to-[#e6e6e6] px-2.5">
                <div className="flex items-center gap-2">
                  <button
                    type="button"
                    aria-label={zh ? "关闭窗口" : "Close window"}
                    onClick={() => setTextEditOpen(false)}
                    className="relative h-3.5 w-3.5 rounded-full border border-black/15 bg-[#ff5f57] after:absolute after:-inset-2 after:content-['']"
                  />
                  <i className="block h-3.5 w-3.5 rounded-full border border-black/15 bg-[#febc2e]" />
                  <i className="block h-3.5 w-3.5 rounded-full border border-black/15 bg-[#28c840]" />
                </div>
                <span className="pointer-events-none absolute inset-0 flex items-center justify-center text-[13px] font-bold text-[#333333]">
                  {fileName || "meow.txt"}
                </span>
              </div>
              <div className="type-mono whitespace-pre-line p-3.5 text-[13px] leading-[1.45] text-[#050505]">
                {zh
                  ? `喵\n喵喵\n喵喵喵\n\n今日待办\n1. 打个小盹\n2. 扑毛线球\n3. 再睡一觉`
                  : `meow\nmeow meow\nmeow meow meow\n\nTo do\n1. Nap\n2. Catch the yarn\n3. Nap again`}
              </div>
            </div>
          )}

          {/* Vertical Amber Volume Slider (`#vol`, auto-closes on idle) */}
          {showVolBar && (
            <div
              id="vol"
              role="slider"
              tabIndex={0}
              data-ui-chrome="true"
              aria-label={zh ? "音量调节" : "Volume"}
              aria-valuemin={0}
              aria-valuemax={100}
              aria-valuenow={volume}
              onPointerDown={(e) => {
                e.stopPropagation();
                const rect = e.currentTarget.getBoundingClientRect();
                const applyY = (clientY: number) => {
                  const pct = Math.round(
                    Math.max(
                      0,
                      Math.min(1, 1 - (clientY - rect.top) / rect.height),
                    ) * 100,
                  );
                  setVolume(pct);
                  setSoundOn(pct > 0);
                  armVolumeAutoClose(1850);
                };
                applyY(e.clientY);
                const onMove = (ev: PointerEvent) => applyY(ev.clientY);
                const onUp = () => {
                  window.removeEventListener("pointermove", onMove);
                  window.removeEventListener("pointerup", onUp);
                  if (soundCfgRef.current.volume > 0) {
                    audioSynth.play(
                      "meow",
                      soundCfgRef.current.volume / 100,
                      soundCfgRef.current.speciesId,
                      true,
                    );
                  }
                  armVolumeAutoClose(1650);
                };
                window.addEventListener("pointermove", onMove);
                window.addEventListener("pointerup", onUp);
              }}
              onKeyDown={(e) => {
                if (e.key === "ArrowUp") {
                  e.preventDefault();
                  setVolume((v) => Math.min(100, v + 5));
                  setSoundOn(true);
                  armVolumeAutoClose(1850);
                } else if (e.key === "ArrowDown") {
                  e.preventDefault();
                  setVolume((v) => {
                    const nv = Math.max(0, v - 5);
                    if (nv === 0) setSoundOn(false);
                    return nv;
                  });
                  armVolumeAutoClose(1850);
                }
              }}
              className="fixed top-1/2 left-[18px] z-30 h-[230px] w-[44px] -translate-y-1/2 overflow-hidden rounded-[99px] bg-[#f6f6f3] shadow-[0_6px_18px_rgba(0,0,0,0.1)] sm:left-[27px]"
            >
              <i
                aria-hidden="true"
                style={{
                  transform: `scaleY(${(soundOn ? volume : 0) / 100})`,
                }}
                className={`pointer-events-none absolute inset-0 block origin-bottom transition-transform duration-75 ${
                  soundOn ? "bg-[#e9b53a]" : "bg-[#d4d4d1]"
                }`}
              />
              <span className="pointer-events-none absolute inset-x-0 bottom-0 flex h-[44px] items-center justify-center text-[#050505]">
                <svg width="20" height="20" viewBox="0 0 24 24" fill="none" aria-hidden="true">
                  <path d="M11 5L6 9H2V15H6L11 19V5Z" fill="currentColor" />
                  <path
                    d="M15.54 8.46C16.47 9.4 17 10.67 17 12C17 13.33 16.47 14.6 15.54 15.54"
                    stroke="currentColor"
                    strokeWidth="2.1"
                    strokeLinecap="round"
                  />
                </svg>
              </span>
            </div>
          )}

          {/* =============================================================== */}
          {/* BOTTOM 11-ACTION DOCK (`#moves`, swipeable tray <xl, 11-col xl) */}
          {/* =============================================================== */}
          <div
            ref={movesDockRef}
            data-ui-chrome="true"
            className="absolute inset-x-3 bottom-3 z-10 mx-auto max-w-[1240px] sm:inset-x-5 sm:bottom-5"
          >
            <div
              id="moves"
              className="strip-scroll touch-pan-x rounded-[24px] bg-[#f6f6f3]/80 px-2 py-1 backdrop-blur-xs xl:rounded-none xl:bg-transparent xl:p-0 xl:backdrop-blur-none"
            >
              <div className="flex items-end gap-1 xl:grid xl:grid-cols-11 xl:gap-0">
                {DOCK_MOVES.map((item) => {
                  const isOn = liveAction === item.id;
                  const isHovered = hoveredDock === item.id;
                  return (
                    <button
                      key={item.id}
                      type="button"
                      aria-pressed={isOn}
                      onMouseEnter={() => setHoveredDock(item.id)}
                      onMouseLeave={() =>
                        setHoveredDock((cur) => (cur === item.id ? null : cur))
                      }
                      onClick={(e) => handleDockClick(item.id, e.currentTarget)}
                      className="group relative flex h-[116px] w-[86px] shrink-0 snap-start flex-col items-center justify-end pb-1.5 text-center sm:h-[128px] sm:w-[98px] xl:w-auto"
                    >
                      <i
                        aria-hidden="true"
                        className={`pointer-events-none absolute bottom-[23px] left-1/2 h-[30px] w-[76px] -translate-x-1/2 rounded-[50%] transition-colors sm:w-[84px] ${
                          isOn
                            ? "bg-[#e9b53a]"
                            : isHovered
                              ? "bg-[#dcdcd9]"
                              : "bg-transparent"
                        }`}
                      />
                      <div className="pointer-events-none relative z-10 -mb-1">
                        <CatCanvas
                          speciesId={currentSpecies.id}
                          primaryColor={primaryOverride}
                          eyeColor={eyeOverride}
                          clip={item.previewClip}
                          fixedPhase={
                            isHovered || isOn ? undefined : item.previewPhase
                          }
                          paused={!isHovered && !isOn}
                          scale={0.48}
                          width={102}
                          height={92}
                          ariaLabel={zh ? item.zh : item.en}
                        />
                      </div>
                      <span
                        className={`relative z-10 max-w-full truncate px-1 text-[13px] leading-[1.2] sm:text-[14px] ${
                          isOn
                            ? "font-bold text-[#050505]"
                            : isHovered
                              ? "font-medium text-[#050505]"
                              : "font-medium text-[#4c4c4a]"
                        }`}
                      >
                        {zh ? item.zh : item.en}
                      </span>
                    </button>
                  );
                })}
              </div>
            </div>
          </div>
        </main>
      ) : (
        /* ================================================================= */
        /* VIEW 2: SPRITE SHEET & RIG INSPECTOR (`#view-sheet`)              */
        /* ================================================================= */
        <main
          id="view-sheet"
          className="relative z-10 mx-auto max-w-[1440px] px-4 pb-[72px] sm:px-7"
        >
          <section
            id="player"
            className="grid grid-cols-1 items-center gap-y-6 pb-7 lg:grid-cols-[minmax(0,1fr)_420px] lg:gap-x-12"
          >
            {/* Left `#view` — Large Stage Cat on Shaded 3D Platform Disc (exact play.catcursor.space/#sheet) */}
            <div
              ref={sheetStageRef}
              data-ui-chrome="true"
              onPointerDown={(e) => {
                rotatingStageRef.current = true;
                try {
                  e.currentTarget.setPointerCapture(e.pointerId);
                } catch {
                  // ignore
                }
                updateSheetDirFromPointer(e.clientX, e.clientY);
              }}
              onPointerMove={(e) => {
                if (!rotatingStageRef.current) return;
                updateSheetDirFromPointer(e.clientX, e.clientY);
              }}
              onPointerUp={(e) => {
                rotatingStageRef.current = false;
                try {
                  e.currentTarget.releasePointerCapture(e.pointerId);
                } catch {
                  // ignore
                }
              }}
              className="relative mx-auto flex aspect-[420/340] w-full max-w-[430px] touch-none cursor-grab items-center justify-center active:cursor-grabbing"
            >
              {/* Shaded 3D Platform Disc + 8 Inset Directional Dots */}
              <svg
                viewBox="0 0 460 210"
                fill="none"
                aria-hidden="true"
                className="pointer-events-none absolute top-[64%] left-1/2 w-[92%] -translate-x-1/2 -translate-y-1/2"
              >
                {/* 3D disc base rim thickness */}
                <ellipse
                  cx="230"
                  cy="112"
                  rx="196"
                  ry="74"
                  fill="#cececa"
                />
                {/* Shaded top disc surface */}
                <ellipse
                  cx="230"
                  cy="105"
                  rx="196"
                  ry="74"
                  fill="#dcdcd8"
                />
                {RING_DIRECTIONS.map((rd) => {
                  const rad = (rd.angleDeg * Math.PI) / 180;
                  const dx = 230 + Math.cos(rad) * 170;
                  const dy = 105 + Math.sin(rad) * 63;
                  const active = sheetDir === rd.dir;
                  return (
                    <circle
                      key={rd.dir}
                      cx={dx}
                      cy={dy}
                      r={active ? 6.5 : 3.6}
                      fill={active ? "#e9b53a" : "#b8b8b3"}
                    />
                  );
                })}
              </svg>

              {/* Desktop-Proportional Real-WASM Stage Cat (locked 1:1 with disc on all screen widths!) */}
              <div className="pointer-events-none relative z-10 -mt-[7%] flex w-[76%] items-center justify-center">
                <CatCanvas
                  speciesId={currentSpecies.id}
                  primaryColor={primaryOverride}
                  eyeColor={eyeOverride}
                  clip={sheetClip}
                  direction={sheetDir}
                  speed={sheetSpeed}
                  paused={!sheetPlaying}
                  fixedPhase={sheetPlaying ? undefined : sheetPhase}
                  showBones={showBones}
                  scale={1.45}
                  width={326}
                  height={276}
                  onPhaseTick={handleStagePhaseTick}
                  ariaLabel={
                    zh
                      ? `${sheetMeta.nameZh} 主舞台预览`
                      : `${sheetMeta.nameEn} stage preview`
                  }
                />
              </div>
            </div>

            {/* Right `#panel` */}
            <div
              id="panel"
              data-ui-chrome="true"
              className="flex flex-col gap-[22px]"
            >
              {/* 16 Clip Pill Buttons (44px touch height) */}
              <div id="clips" className="flex flex-wrap gap-1.5">
                {CLIPS_CATALOG.map((clip) => {
                  const active = sheetClip === clip.id;
                  return (
                    <button
                      key={clip.id}
                      type="button"
                      aria-pressed={active}
                      onClick={() => {
                        setSheetClip(clip.id);
                        setSheetFrame(0);
                      }}
                      className={`inline-flex h-[44px] items-center justify-center rounded-[22px] px-3.5 text-[14px] transition-colors sm:text-[15px] ${
                        active
                          ? "bg-[#e9b53a] font-bold text-[#050505]"
                          : "bg-[#f6f6f3] font-medium text-[#4c4c4a] hover:bg-[#dcdcd9] hover:text-[#050505]"
                      }`}
                    >
                      {zh ? clip.nameZh : clip.nameEn}
                    </button>
                  );
                })}
              </div>

              {/* `#transport`: 44x44 Prev / Play-Pause / Next + Frame N of M + `#scrub` */}
              <div className="space-y-3">
                <div className="flex items-center gap-2">
                  <button
                    type="button"
                    aria-label={zh ? "上一帧" : "Previous frame"}
                    onClick={() => {
                      setSheetPlaying(false);
                      setSheetFrame(
                        (f) => (f - 1 + sheetMeta.frames) % sheetMeta.frames,
                      );
                    }}
                    className="inline-flex h-[44px] w-[44px] shrink-0 items-center justify-center rounded-full bg-[#f6f6f3] text-[#050505] transition-colors hover:bg-[#dcdcd9]"
                  >
                    <svg width="18" height="18" viewBox="0 0 24 24" fill="none" aria-hidden="true">
                      <path
                        d="M15 18L9 12L15 6"
                        stroke="currentColor"
                        strokeWidth="2.4"
                        strokeLinecap="round"
                        strokeLinejoin="round"
                      />
                    </svg>
                  </button>

                  <button
                    type="button"
                    aria-label={
                      sheetPlaying
                        ? zh
                          ? "暂停"
                          : "Pause"
                        : zh
                          ? "播放"
                          : "Play"
                    }
                    onClick={() => setSheetPlaying((p) => !p)}
                    className="inline-flex h-[44px] w-[44px] shrink-0 items-center justify-center rounded-full bg-[#f6f6f3] text-[#050505] transition-colors hover:bg-[#dcdcd9]"
                  >
                    {sheetPlaying ? (
                      <svg width="18" height="18" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
                        <rect x="6.5" y="5" width="3.8" height="14" rx="1.2" />
                        <rect x="13.7" y="5" width="3.8" height="14" rx="1.2" />
                      </svg>
                    ) : (
                      <svg width="18" height="18" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
                        <path d="M7 5.5L18 12L7 18.5V5.5Z" />
                      </svg>
                    )}
                  </button>

                  <button
                    type="button"
                    aria-label={zh ? "下一帧" : "Next frame"}
                    onClick={() => {
                      setSheetPlaying(false);
                      setSheetFrame((f) => (f + 1) % sheetMeta.frames);
                    }}
                    className="inline-flex h-[44px] w-[44px] shrink-0 items-center justify-center rounded-full bg-[#f6f6f3] text-[#050505] transition-colors hover:bg-[#dcdcd9]"
                  >
                    <svg width="18" height="18" viewBox="0 0 24 24" fill="none" aria-hidden="true">
                      <path
                        d="M9 18L15 12L9 6"
                        stroke="currentColor"
                        strokeWidth="2.4"
                        strokeLinecap="round"
                        strokeLinejoin="round"
                      />
                    </svg>
                  </button>

                  <span className="ml-2 text-[15px] font-medium tabular-nums text-[#4c4c4a]">
                    {zh
                      ? `第 ${sheetFrame + 1} / ${sheetMeta.frames} 帧`
                      : `Frame ${sheetFrame + 1} of ${sheetMeta.frames}`}
                  </span>
                </div>

                <input
                  type="range"
                  aria-label={zh ? "帧进度条" : "Frame scrubber"}
                  min={0}
                  max={Math.max(1, sheetMeta.frames - 1)}
                  step={1}
                  value={Math.min(sheetFrame, sheetMeta.frames - 1)}
                  onChange={(e) => {
                    setSheetPlaying(false);
                    setSheetFrame(Number(e.target.value));
                  }}
                  className="sheet-scrub block"
                />
              </div>

              {/* `#aim`: 144px 3x3 `#dirs` pad + `#opts` (Speed pills fit 1 row even on 375px + clean Show bones) */}
              <div className="grid grid-cols-[144px_minmax(0,1fr)] items-start gap-3.5 sm:gap-6">
                <div className="grid grid-cols-3 gap-[6px]">
                  {DIRS_PAD.map((cell) => {
                    if (cell.dir === "center") {
                      return (
                        <p
                          key="center"
                          className="m-0 flex h-[44px] w-[44px] items-center justify-center"
                        >
                          <span className="h-2 w-2 rounded-full bg-[#b9b9b6]" />
                        </p>
                      );
                    }
                    const active = sheetDir === cell.dir;
                    return (
                      <button
                        key={cell.dir}
                        type="button"
                        aria-label={zh ? cell.labelZh : cell.labelEn}
                        aria-pressed={active}
                        onClick={() => setSheetDir(cell.dir as Direction8)}
                        className={`inline-flex h-[44px] w-[44px] items-center justify-center rounded-full transition-colors ${
                          active
                            ? "bg-[#e9b53a] text-[#050505]"
                            : "bg-[#f6f6f3] text-[#4c4c4a] hover:bg-[#dcdcd9] hover:text-[#050505]"
                        }`}
                      >
                        <svg
                          width="18"
                          height="18"
                          viewBox="0 0 24 24"
                          fill="none"
                          aria-hidden="true"
                          style={{ transform: `rotate(${cell.rotDeg ?? 0}deg)` }}
                        >
                          <path
                            d="M5 12H19M13 6L19 12L13 18"
                            stroke="currentColor"
                            strokeWidth="2.2"
                            strokeLinecap="round"
                            strokeLinejoin="round"
                          />
                        </svg>
                      </button>
                    );
                  })}
                </div>

                <div className="flex flex-col gap-3">
                  <div className="flex flex-wrap gap-1.5">
                    {[0.25, 0.5, 1].map((sp) => {
                      const active = sheetSpeed === sp;
                      return (
                        <button
                          key={sp}
                          type="button"
                          aria-pressed={active}
                          onClick={() => setSheetSpeed(sp)}
                          className={`inline-flex h-[44px] items-center justify-center rounded-[22px] px-3 text-[15px] tabular-nums transition-colors sm:px-3.5 ${
                            active
                              ? "bg-[#e9b53a] font-bold text-[#050505]"
                              : "bg-[#f6f6f3] font-medium text-[#4c4c4a] hover:bg-[#dcdcd9] hover:text-[#050505]"
                          }`}
                        >
                          {sp}x
                        </button>
                      );
                    })}
                  </div>

                  <div>
                    <button
                      type="button"
                      aria-pressed={showBones}
                      onClick={() => setShowBones((b) => !b)}
                      className={`inline-flex h-[44px] items-center justify-center rounded-[22px] px-5 text-[15px] whitespace-nowrap transition-colors ${
                        showBones
                          ? "bg-[#e9b53a] font-bold text-[#050505]"
                          : "bg-[#f6f6f3] font-medium text-[#4c4c4a] hover:bg-[#dcdcd9] hover:text-[#050505]"
                      }`}
                    >
                      {zh ? "显示骨骼" : "Show bones"}
                    </button>
                  </div>
                </div>
              </div>
            </div>
          </section>

          {/* Bottom `#rows`: All 16 Memoized Single-Canvas 16-Frame Sprite Strips */}
          <div id="rows" data-ui-chrome="true">
            {CLIPS_CATALOG.map((clip) => {
              const isActive = sheetClip === clip.id;
              return (
                <SpriteStripRow
                  key={clip.id}
                  locale={locale}
                  clip={clip}
                  speciesId={currentSpecies.id}
                  primaryColor={primaryOverride}
                  eyeColor={eyeOverride}
                  direction={sheetDir}
                  showBones={showBones}
                  isActiveClip={isActive}
                  activeFrame={isActive ? sheetFrame : 0}
                  onSelectFrame={(idx) => handleSelectStripFrame(clip.id, idx)}
                  onSelectTitle={() => handleSelectStripTitle(clip.id)}
                />
              );
            })}
          </div>
        </main>
      )}
    </div>
  );
}
