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
  type ClipId,
  type Direction8,
  type SpeciesId,
} from "@/lib/tailkitty-data";

export interface CatCanvasProps {
  speciesId: SpeciesId;
  primaryColor?: string | null;
  eyeColor?: string | null;
  clip: ClipId;
  /** Defaults to `"desktop"` (`prefs_shared.rs`: `112.5°` for Cow Cat, `135°` DownLeft for Black & Orange). */
  direction?: Direction8 | "desktop";
  speed?: number;
  paused?: boolean;
  /** When set in [0, 1], renders a deterministic single frame with zero RAF loop. */
  fixedPhase?: number;
  showBones?: boolean;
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
  direction = "desktop",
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
  const slotRef = React.useRef<number | null>(null);
  const seedRef = React.useRef<number>(0);
  if (seedRef.current === 0) {
    seedRef.current = Math.floor(Math.random() * 0x7fff_fffe) + 1;
  }
  const tickRef = React.useRef(onPhaseTick);
  tickRef.current = onPhaseTick;

  const [ready, setReady] = React.useState<boolean>(() => Boolean(getLoadedPawWasm()));

  // Release persistent `LivePreviewSlot` strictly on component unmount so clip switches
  // crossfade smoothly with 180ms C2 quintic bone blending (`blend_poses`).
  React.useEffect(() => {
    return () => {
      if (slotRef.current !== null) {
        getLoadedPawWasm()?.preview_slot_free(slotRef.current);
        slotRef.current = null;
      }
    };
  }, []);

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

    const blitPtr = (wasm: PawWasmExports, ptr: number) => {
      const rw = wasm.clip_buf_width();
      const rh = wasm.clip_buf_height();
      if (canvas.width !== rw || canvas.height !== rh) {
        canvas.width = rw;
        canvas.height = rh;
      }
      blitWasmRgbaToCanvas(ctx, wasm.memory, ptr, rw, rh);
    };

    const renderStaticPhase = (wasm: PawWasmExports, phase: number) => {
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
      blitPtr(wasm, ptr);
    };

    const renderLiveStep = (wasm: PawWasmExports, dtSec: number) => {
      if (slotRef.current === null) {
        slotRef.current = wasm.preview_slot_alloc(seedRef.current);
      }
      const ptr = wasm.preview_slot_render(
        slotRef.current,
        spIdx,
        pRgb,
        eRgb,
        cIdx,
        dIdx,
        dtSec,
        speed,
        showBones ? 1 : 0,
        width,
        height,
        dpr,
        scale,
      );
      blitPtr(wasm, ptr);
      return wasm.preview_last_phase();
    };

    let lastTs = performance.now();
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
      const phase = renderLiveStep(activeWasm, paused ? 0 : dt);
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
        renderStaticPhase(wasm, ((fixedPhase % 1) + 1) % 1);
        return;
      }

      // Paint immediately with dt=0 so there is zero blank flash while preserving slot state
      const initialPhase = renderLiveStep(wasm, 0);
      tickRef.current?.(initialPhase);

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
  ]);

  return (
    <canvas
      ref={canvasRef}
      width={width}
      height={height}
      style={{
        width: `${width}px`,
        maxWidth: "100%",
        height: "auto",
        aspectRatio: `${width} / ${height}`,
      }}
      role="img"
      aria-label={ariaLabel}
      className={`block transition-opacity duration-150 ${
        ready ? "opacity-100" : "opacity-0"
      }${className ? ` ${className}` : ""}`}
    />
  );
}
