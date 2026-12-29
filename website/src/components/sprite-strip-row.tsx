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
import type { ClipMeta, Direction8, Locale, SpeciesId } from "@/lib/tailkitty-data";

export interface SpriteStripRowProps {
  locale: Locale;
  clip: ClipMeta;
  speciesId: SpeciesId;
  primaryColor?: string | null;
  eyeColor?: string | null;
  direction: Direction8;
  showBones: boolean;
  isActiveClip: boolean;
  activeFrame: number;
  onSelectFrame: (frameIndex: number) => void;
  onSelectTitle: () => void;
}

/**
 * Single-canvas 16-frame sampled sprite strip row matching `play.catcursor.space/#sheet` `#rows`:
 * - Samples up to 16 evenly spaced frames (`16 of 32 frames, 4 s` or `12 frames, 0.44 s`).
 * - At wide viewports (`>= 1220px` container), renders a crisp `1 × N` horizontal row;
 *   at medium widths (`>= 620px`), wraps into an `8 × 2` grid; on mobile, `4 × 4`.
 * - Positions a single gliding `#e9b53a` `.now` amber oval underneath the active frame.
 */
export function SpriteStripRow({
  locale,
  clip,
  speciesId,
  primaryColor,
  eyeColor,
  direction,
  showBones,
  isActiveClip,
  activeFrame,
  onSelectFrame,
  onSelectTitle,
}: SpriteStripRowProps) {
  const zh = locale === "zh";
  const wrapperRef = React.useRef<HTMLDivElement | null>(null);
  const canvasRef = React.useRef<HTMLCanvasElement | null>(null);

  const sampleCount = Math.min(16, clip.frames);
  const [gridLayout, setGridLayout] = React.useState<{
    cols: number;
    cellW: number;
    cellH: number;
  }>({
    cols: sampleCount,
    cellW: 85,
    cellH: 104,
  });

  // Measure container width so strip adapts cleanly between 1x16, 8x2, and 4x4 with zero horizontal overflow
  React.useEffect(() => {
    const el = wrapperRef.current;
    if (!el) return;
    const measure = () => {
      const w = Math.max(280, Math.floor(el.getBoundingClientRect().width));
      const cols = w >= 1040 ? sampleCount : w >= 560 ? Math.min(8, sampleCount) : Math.min(4, sampleCount);
      const cellW = Math.max(58, Math.min(92, Math.floor(w / cols)));
      const cellH = cols === sampleCount ? 104 : 116;
      setGridLayout((prev) =>
        prev.cols === cols && prev.cellW === cellW && prev.cellH === cellH
          ? prev
          : { cols, cellW, cellH },
      );
    };
    measure();
    const ro = new ResizeObserver(measure);
    ro.observe(el);
    return () => ro.disconnect();
  }, [sampleCount]);

  // Render entire 16-frame strip in ONE single WASM call
  React.useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const ctx = canvas.getContext("2d");
    if (!ctx) return;

    let cancelled = false;
    const dpr = Math.min(window.devicePixelRatio || 1, 2);

    loadPawWasm()
      .then((wasm) => {
        if (cancelled) return;
        const ptr = wasm.strip_render(
          speciesToIdx(speciesId),
          hexToRgbU32(primaryColor),
          hexToRgbU32(eyeColor),
          clipToIdx(clip.id),
          dirToIdx(direction),
          showBones ? 1 : 0,
          sampleCount,
          gridLayout.cols,
          gridLayout.cellW,
          gridLayout.cellH,
          dpr,
          0.52,
        );
        const pw = wasm.clip_buf_width();
        const ph = wasm.clip_buf_height();
        canvas.width = pw;
        canvas.height = ph;
        blitWasmRgbaToCanvas(ctx, wasm.memory, ptr, pw, ph);
      })
      .catch(() => {});

    return () => {
      cancelled = true;
    };
  }, [
    speciesId,
    primaryColor,
    eyeColor,
    clip.id,
    direction,
    showBones,
    sampleCount,
    gridLayout,
  ]);

  const rows = Math.ceil(sampleCount / gridLayout.cols);
  const totalW = gridLayout.cols * gridLayout.cellW;
  const totalH = rows * gridLayout.cellH;

  const activeSampleIdx = Math.min(
    sampleCount - 1,
    Math.floor((activeFrame / Math.max(1, clip.frames)) * sampleCount),
  );
  const activeCol = activeSampleIdx % gridLayout.cols;
  const activeRow = Math.floor(activeSampleIdx / gridLayout.cols);

  const durText = Number.isInteger(clip.durationSec)
    ? `${clip.durationSec} s`
    : `${Number(clip.durationSec.toFixed(2))} s`;
  const framesMeta =
    sampleCount < clip.frames
      ? zh
        ? `${sampleCount} / ${clip.frames} 帧，${durText}`
        : `${sampleCount} of ${clip.frames} frames, ${durText}`
      : zh
        ? `${clip.frames} 帧，${durText}`
        : `${clip.frames} frames, ${durText}`;

  return (
    <section className="border-t border-[#d4d4d1] py-5">
      <h3 className="mb-3 flex flex-wrap items-baseline gap-2.5 text-[18px] font-bold text-[#050505]">
        <button
          type="button"
          onClick={onSelectTitle}
          className="hover:underline cursor-pointer"
        >
          {zh ? clip.nameZh : clip.nameEn}
        </button>
        <span className="text-[14px] font-medium text-[#4c4c4a]">
          {framesMeta}
        </span>
      </h3>

      <div ref={wrapperRef} className="relative w-full">
        {/* Gliding .now amber oval beneath the active frame */}
        {isActiveClip && (
          <div
            aria-hidden="true"
            style={{
              width: Math.min(64, gridLayout.cellW * 0.76),
              height: 24,
              left:
                activeCol * gridLayout.cellW +
                (gridLayout.cellW - Math.min(64, gridLayout.cellW * 0.76)) * 0.5,
              top: activeRow * gridLayout.cellH + gridLayout.cellH * 0.68,
            }}
            className="pointer-events-none absolute rounded-[50%] bg-[#e9b53a] transition-[left,top] duration-75"
          />
        )}

        <canvas
          ref={canvasRef}
          style={{ width: totalW, height: totalH }}
          onClick={(e) => {
            const rect = e.currentTarget.getBoundingClientRect();
            const lx = e.clientX - rect.left;
            const ly = e.clientY - rect.top;
            const col = Math.min(
              gridLayout.cols - 1,
              Math.max(0, Math.floor(lx / gridLayout.cellW)),
            );
            const row = Math.min(
              rows - 1,
              Math.max(0, Math.floor(ly / gridLayout.cellH)),
            );
            const sampleIdx = Math.min(sampleCount - 1, row * gridLayout.cols + col);
            const targetFrame = Math.floor((sampleIdx / sampleCount) * clip.frames);
            onSelectFrame(targetFrame);
          }}
          role="button"
          tabIndex={0}
          aria-label={
            zh
              ? `${clip.nameZh} 序列帧条带（点击跳至对应帧）`
              : `${clip.nameEn} sprite strip (click any frame to inspect)`
          }
          onKeyDown={(e) => {
            if (e.key === "Enter" || e.key === " ") {
              e.preventDefault();
              onSelectFrame(0);
            }
          }}
          className="relative z-10 block cursor-pointer"
        />
      </div>
    </section>
  );
}
