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
 * Single-canvas 16-frame sampled sprite strip row matching `play.catcursor.space/#sheet` `#rows`.
 * Memoized so inactive rows never re-render when the active clip's frame counter advances.
 */
function SpriteStripRowInner({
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
    cellW: 80,
    cellH: 104,
  });

  // Measure container width so strip adapts cleanly between 1x16, 8x2, and 4x4 with zero horizontal overflow
  React.useEffect(() => {
    const el = wrapperRef.current;
    if (!el) return;
    const measure = () => {
      const w = Math.max(260, Math.floor(el.getBoundingClientRect().width));
      const cols =
        w >= 1040
          ? sampleCount
          : w >= 540
            ? Math.min(8, sampleCount)
            : Math.min(4, sampleCount);
      const cellW = Math.max(52, Math.min(90, Math.floor(w / cols)));
      const cellH = cols === sampleCount ? 104 : 112;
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

    const paintStrip = (wasm: PawWasmExports) => {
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
        0.54,
      );
      const pw = wasm.clip_buf_width();
      const ph = wasm.clip_buf_height();
      if (canvas.width !== pw || canvas.height !== ph) {
        canvas.width = pw;
        canvas.height = ph;
      }
      blitWasmRgbaToCanvas(ctx, wasm.memory, ptr, pw, ph);
    };

    const cached = getLoadedPawWasm();
    if (cached) {
      paintStrip(cached);
    } else {
      loadPawWasm()
        .then(paintStrip)
        .catch(() => {});
    }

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

  const activeSampleIdx = isActiveClip
    ? Math.min(
        sampleCount - 1,
        Math.floor((activeFrame / Math.max(1, clip.frames)) * sampleCount),
      )
    : 0;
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
          className="min-h-[36px] hover:underline cursor-pointer"
        >
          {zh ? clip.nameZh : clip.nameEn}
        </button>
        <span className="text-[14px] font-medium text-[#4c4c4a]">
          {framesMeta}
        </span>
      </h3>

      <div ref={wrapperRef} className="relative w-full overflow-hidden">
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
          style={{
            width: `${totalW}px`,
            maxWidth: "100%",
            height: "auto",
            aspectRatio: `${totalW} / ${totalH}`,
          }}
          onClick={(e) => {
            const rect = e.currentTarget.getBoundingClientRect();
            const lx = e.clientX - rect.left;
            const ly = e.clientY - rect.top;
            const col = Math.min(
              gridLayout.cols - 1,
              Math.max(0, Math.floor((lx / Math.max(1, rect.width)) * gridLayout.cols)),
            );
            const row = Math.min(
              rows - 1,
              Math.max(0, Math.floor((ly / Math.max(1, rect.height)) * rows)),
            );
            const sampleIdx = Math.min(
              sampleCount - 1,
              row * gridLayout.cols + col,
            );
            const targetFrame = Math.floor(
              (sampleIdx / sampleCount) * clip.frames,
            );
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
          className="relative z-10 block max-w-full cursor-pointer"
        />
      </div>
    </section>
  );
}

export const SpriteStripRow = React.memo(SpriteStripRowInner);
