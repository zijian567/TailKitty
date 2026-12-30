"use client";

import * as React from "react";
import {
  blitWasmRgbaToCanvas,
  clipToIdx,
  dirToIdx,
  getLoadedPawWasm,
  hexToRgbU32,
  loadPawWasm,
  speciesToIdx,
  type PawWasmExports,
} from "@/lib/paw-wasm";
import {
  CLIPS_CATALOG,
  type ClipId,
  type Direction8,
  type SpeciesId,
} from "@/lib/tailkitty-data";

export interface CatCanvasProps {
  speciesId: SpeciesId;
  primaryColor?: string | null;
  eyeColor?: string | null;
  clip: ClipId;
  direction?: Direction8;
  speed?: number;
  paused?: boolean;
  /** When set in [0, 1], renders a deterministic single frame with zero RAF loop. */
  fixedPhase?: number;
  showBones?: boolean;
  /** Renders only the die-cut cat head + pointed ears for circular avatar badges. */
  headOnly?: boolean;
  scale?: number;
  width?: number;
  height?: number;
  className?: string;
  ariaLabel?: string;
  onPhaseTick?: (phase: number) => void;
}

/**
 * Pixel-exact TailKitty procedural renderer backed by real Rust
 * `paw-core::clips::evaluate_clip_pose` + `paw-render::sticker::StickerRenderer` (`tiny-skia`)
 * compiled into `paw_wasm.wasm`.
 *
 * Performance & lifecycle guarantees:
 * - Zero leaked event listeners (all DOM listeners & observers are registered and cleaned up
 *   synchronously in `useEffect`, never inside `.then()`).
 * - Automatic `IntersectionObserver` sleep: off-screen canvases consume 0% background CPU.
 * - Instant synchronous Frame-0 paint whenever WASM is already cached.
 */
export function CatCanvas({
  speciesId,
  primaryColor,
  eyeColor,
  clip,
  direction = "down-right",
  speed = 1,
  paused = false,
  fixedPhase,
  showBones = false,
  headOnly = false,
  scale = 1.0,
  width = 160,
  height = 140,
  className,
  ariaLabel = "TailKitty real Rust SDF cat preview",
  onPhaseTick,
}: CatCanvasProps) {
  const canvasRef = React.useRef<HTMLCanvasElement | null>(null);
  const tickRef = React.useRef(onPhaseTick);
  tickRef.current = onPhaseTick;

  const [ready, setReady] = React.useState<boolean>(() => Boolean(getLoadedPawWasm()));

  const clipDuration = React.useMemo(
    () => CLIPS_CATALOG.find((c) => c.id === clip)?.durationSec ?? 2.4,
    [clip],
  );

  React.useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const ctx = canvas.getContext("2d");
    if (!ctx) return;

    let cancelled = false;
    let rafId = 0;
    let inView = true;
    let activeWasm: PawWasmExports | null = getLoadedPawWasm();

    const dpr = Math.min(window.devicePixelRatio || 1, 2);
    const spIdx = speciesToIdx(speciesId);
    const pRgb = hexToRgbU32(primaryColor);
    const eRgb = hexToRgbU32(eyeColor);
    const cIdx = clipToIdx(clip);
    const dIdx = dirToIdx(direction);

    const renderPhase = (wasm: PawWasmExports, phase: number) => {
      const ptr = wasm.clip_render(
        spIdx,
        pRgb,
        eRgb,
        cIdx,
        dIdx,
        phase,
        showBones ? 1 : 0,
        headOnly ? 1 : 0,
        width,
        height,
        dpr,
        scale,
      );
      const rw = wasm.clip_buf_width();
      const rh = wasm.clip_buf_height();
      if (canvas.width !== rw || canvas.height !== rh) {
        canvas.width = rw;
        canvas.height = rh;
      }
      blitWasmRgbaToCanvas(ctx, wasm.memory, ptr, rw, rh);
    };

    let lastTs = performance.now();
    let elapsed = 0;
    let loopRunning = false;

    const stopLoop = () => {
      if (rafId) {
        cancelAnimationFrame(rafId);
        rafId = 0;
      }
      loopRunning = false;
    };

    const drawFrame = (ts: number) => {
      loopRunning = false;
      if (cancelled || !activeWasm) return;
      const dt = Math.min(0.05, Math.max(0, (ts - lastTs) / 1000));
      lastTs = ts;
      if (!paused) {
        elapsed += dt * speed;
      }
      const phase = (((elapsed / clipDuration) % 1) + 1) % 1;
      renderPhase(activeWasm, phase);
      tickRef.current?.(phase);

      if (!paused && inView && !document.hidden) {
        loopRunning = true;
        rafId = requestAnimationFrame(drawFrame);
      }
    };

    const startOrSync = (wasm: PawWasmExports) => {
      if (cancelled) return;
      activeWasm = wasm;
      setReady(true);

      if (typeof fixedPhase === "number") {
        stopLoop();
        renderPhase(wasm, ((fixedPhase % 1) + 1) % 1);
        return;
      }

      // Always paint at least one crisp frame immediately so there is zero blank flash
      renderPhase(wasm, (((elapsed / clipDuration) % 1) + 1) % 1);

      if (!paused && inView && !document.hidden && !loopRunning) {
        lastTs = performance.now();
        loopRunning = true;
        rafId = requestAnimationFrame(drawFrame);
      }
    };

    const onVis = () => {
      if (cancelled || !activeWasm || typeof fixedPhase === "number") return;
      if (document.hidden || !inView || paused) {
        stopLoop();
      } else if (!loopRunning) {
        lastTs = performance.now();
        loopRunning = true;
        rafId = requestAnimationFrame(drawFrame);
      }
    };

    let io: IntersectionObserver | null = null;
    if (typeof IntersectionObserver !== "undefined" && typeof fixedPhase !== "number") {
      io = new IntersectionObserver(
        (entries) => {
          const entry = entries[0];
          if (!entry) return;
          inView = entry.isIntersecting;
          onVis();
        },
        { rootMargin: "120px" },
      );
      io.observe(canvas);
    }

    document.addEventListener("visibilitychange", onVis);

    if (activeWasm) {
      startOrSync(activeWasm);
    } else {
      loadPawWasm()
        .then((wasm) => {
          if (!cancelled) startOrSync(wasm);
        })
        .catch(() => {});
    }

    return () => {
      cancelled = true;
      stopLoop();
      io?.disconnect();
      document.removeEventListener("visibilitychange", onVis);
    };
  }, [
    speciesId,
    primaryColor,
    eyeColor,
    clip,
    direction,
    speed,
    paused,
    fixedPhase,
    showBones,
    headOnly,
    scale,
    width,
    height,
    clipDuration,
  ]);

  return (
    <canvas
      ref={canvasRef}
      width={width}
      height={height}
      style={{ width, height }}
      role="img"
      aria-label={ariaLabel}
      className={`block transition-opacity duration-150 ${
        ready ? "opacity-100" : "opacity-0"
      }${className ? ` ${className}` : ""}`}
    />
  );
}
