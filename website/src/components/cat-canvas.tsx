"use client";

import * as React from "react";
import {
  blitWasmRgbaToCanvas,
  clipToIdx,
  dirToIdx,
  hexToRgbU32,
  loadPawWasm,
  speciesToIdx,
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
  /** When set in [0, 1], renders a deterministic single frame with zero RAF loop (ideal for sprite strips & scrubber). */
  fixedPhase?: number;
  showBones?: boolean;
  /** Renders only the die-cut cat head + pointed ears (`populate_character_sdf` `head_only = true`) for circular avatar badges. */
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

    const dpr = Math.min(window.devicePixelRatio || 1, 2);
    const pw = Math.round(width * dpr);
    const ph = Math.round(height * dpr);
    canvas.width = pw;
    canvas.height = ph;

    loadPawWasm()
      .then((wasm) => {
        if (cancelled) return;

        const spIdx = speciesToIdx(speciesId);
        const pRgb = hexToRgbU32(primaryColor);
        const eRgb = hexToRgbU32(eyeColor);
        const cIdx = clipToIdx(clip);
        const dIdx = dirToIdx(direction);

        const renderPhase = (phase: number) => {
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

        // Deterministic single-frame render (used for sprite strips & manual frame scrubber)
        if (typeof fixedPhase === "number") {
          renderPhase(((fixedPhase % 1) + 1) % 1);
          return;
        }

        let lastTs = performance.now();
        let elapsed = 0;

        const drawFrame = (ts: number) => {
          if (cancelled) return;
          const dt = Math.min(0.05, Math.max(0, (ts - lastTs) / 1000));
          lastTs = ts;
          if (!paused) {
            elapsed += dt * speed;
          }
          const phase = (((elapsed / clipDuration) % 1) + 1) % 1;
          renderPhase(phase);
          tickRef.current?.(phase);

          if (!paused && !document.hidden) {
            rafId = requestAnimationFrame(drawFrame);
          }
        };

        rafId = requestAnimationFrame(drawFrame);

        const onVis = () => {
          if (!document.hidden && !paused && !cancelled) {
            lastTs = performance.now();
            rafId = requestAnimationFrame(drawFrame);
          }
        };
        document.addEventListener("visibilitychange", onVis);

        return () => {
          document.removeEventListener("visibilitychange", onVis);
        };
      })
      .catch(() => {});

    return () => {
      cancelled = true;
      cancelAnimationFrame(rafId);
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
      className={className ? `block ${className}` : "block"}
    />
  );
}
