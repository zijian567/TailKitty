"use client";

import * as React from "react";
import {
  audioSynth,
  computeEffectiveVolume,
  type MixerState,
} from "@/lib/audio-synth";
import {
  blitWasmRgbaToCanvas,
  eventCodeToSoundItem,
  getLoadedPawWasm,
  hexToRgbU32,
  loadPawWasm,
  speciesToIdx,
  type PawWasmExports,
} from "@/lib/paw-wasm";
import type { SpeciesId } from "@/lib/tailkitty-data";

export interface LiveCursorCatProps {
  enabled: boolean;
  speciesId: SpeciesId;
  primaryColor?: string | null;
  eyeColor?: string | null;
  mixer: MixerState;
}

/**
 * Real-time click-through desktop companion cat overlay for the Landing Page (`/`),
 * mirroring `catcursor.space`'s immediate cursor-following experience while running
 * TailKitty's authentic Rust `PetController` + `StickerRenderer` + `SynthEngine`.
 */
export function LiveCursorCat({
  enabled,
  speciesId,
  primaryColor,
  eyeColor,
  mixer,
}: LiveCursorCatProps) {
  const canvasRef = React.useRef<HTMLCanvasElement | null>(null);
  const wasmRef = React.useRef<PawWasmExports | null>(null);
  const [fineDesktop, setFineDesktop] = React.useState<boolean>(false);

  const mixerRef = React.useRef(mixer);
  mixerRef.current = mixer;
  const speciesRef = React.useRef(speciesId);
  speciesRef.current = speciesId;

  React.useEffect(() => {
    const check = () => {
      const fine = window.matchMedia("(any-pointer: fine)").matches;
      setFineDesktop(fine && window.innerWidth >= 1024);
    };
    check();
    window.addEventListener("resize", check);
    return () => window.removeEventListener("resize", check);
  }, []);

  React.useEffect(() => {
    const wasm = wasmRef.current;
    if (!wasm) return;
    wasm.pg_set_appearance(
      speciesToIdx(speciesId),
      hexToRgbU32(primaryColor),
      hexToRgbU32(eyeColor),
      1.0,
      0,
    );
  }, [speciesId, primaryColor, eyeColor]);

  React.useEffect(() => {
    if (!enabled || !fineDesktop) return;
    const canvas = canvasRef.current;
    if (!canvas) return;
    const ctx = canvas.getContext("2d");
    if (!ctx) return;

    let cancelled = false;
    let rafId = 0;

    const isInteractiveTarget = (target: EventTarget | null): boolean => {
      if (!(target instanceof Element)) return false;
      return Boolean(
        target.closest(
          "button, a, input, select, textarea, dialog, video, [role='slider'], [role='switch']",
        ),
      );
    };

    const syncViewport = () => {
      const wasm = wasmRef.current;
      if (!wasm) return;
      const w = window.innerWidth;
      const h = window.innerHeight;
      const dpr = Math.min(window.devicePixelRatio || 1, 1.75);
      wasm.pg_set_stage_insets(112, 64, 36, 64);
      wasm.pg_resize(w, h, dpr, performance.now());
      canvas.style.width = `${w}px`;
      canvas.style.height = `${h}px`;
      canvas.width = wasm.pg_pixel_width();
      canvas.height = wasm.pg_pixel_height();
    };

    const onPointerMove = (e: PointerEvent) => {
      const wasm = wasmRef.current;
      if (!wasm || e.pointerType !== "mouse") return;
      wasm.pg_pointer_move(e.clientX, e.clientY, performance.now());
    };

    const onPointerDown = (e: PointerEvent) => {
      const wasm = wasmRef.current;
      if (!wasm || e.pointerType !== "mouse") return;
      if (isInteractiveTarget(e.target)) return;
      wasm.pg_pointer_down(e.button, e.clientX, e.clientY, performance.now());
    };

    const onPointerUp = () => {
      wasmRef.current?.pg_pointer_up(performance.now());
    };

    const onWheel = (e: WheelEvent) => {
      const wasm = wasmRef.current;
      if (!wasm) return;
      if (e.target instanceof Element && e.target.closest("dialog")) return;
      wasm.pg_scroll(e.deltaY, performance.now());
    };

    let lastNow = performance.now();

    const tick = () => {
      if (cancelled) return;
      const wasm = wasmRef.current;
      if (wasm && !document.hidden) {
        const now = performance.now();
        const dt = Math.min(0.05, Math.max(0.001, (now - lastNow) / 1000));
        lastNow = now;

        const ptr = wasm.pg_step_and_render(dt, now, 0);
        const pw = wasm.pg_pixel_width();
        const ph = wasm.pg_pixel_height();
        if (canvas.width !== pw || canvas.height !== ph) {
          canvas.width = pw;
          canvas.height = ph;
        }
        blitWasmRgbaToCanvas(ctx, wasm.memory, ptr, pw, ph);

        let evCode = wasm.pg_pop_sound_event();
        while (evCode >= 0) {
          const item = eventCodeToSoundItem(evCode);
          const gain = computeEffectiveVolume(mixerRef.current, item, false);
          if (gain > 0.001) {
            audioSynth.playEventCode(
              evCode,
              gain,
              speciesRef.current,
              false,
            );
          }
          evCode = wasm.pg_pop_sound_event();
        }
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

    // Register all listeners synchronously in `useEffect` so cleanup is 100% deterministic!
    window.addEventListener("resize", syncViewport);
    window.addEventListener("pointermove", onPointerMove, { passive: true });
    window.addEventListener("pointerdown", onPointerDown, { passive: true });
    window.addEventListener("pointerup", onPointerUp, { passive: true });
    window.addEventListener("blur", onPointerUp);
    window.addEventListener("wheel", onWheel, { passive: true });
    document.addEventListener("visibilitychange", onVis);

    const startWithWasm = (wasm: PawWasmExports) => {
      if (cancelled) return;
      wasmRef.current = wasm;
      wasm.pg_set_appearance(
        speciesToIdx(speciesId),
        hexToRgbU32(primaryColor),
        hexToRgbU32(eyeColor),
        1.0,
        0,
      );
      wasm.pg_set_stage_insets(112, 64, 36, 64);
      const w = window.innerWidth;
      const h = window.innerHeight;
      const dpr = Math.min(window.devicePixelRatio || 1, 1.75);
      wasm.pg_init_ambient(w, h, dpr, performance.now());
      canvas.style.width = `${w}px`;
      canvas.style.height = `${h}px`;
      canvas.width = wasm.pg_pixel_width();
      canvas.height = wasm.pg_pixel_height();
      lastNow = performance.now();
      rafId = requestAnimationFrame(tick);
    };

    const cached = getLoadedPawWasm();
    if (cached) {
      startWithWasm(cached);
    } else {
      loadPawWasm()
        .then(startWithWasm)
        .catch(() => {});
    }

    return () => {
      cancelled = true;
      if (rafId) cancelAnimationFrame(rafId);
      window.removeEventListener("resize", syncViewport);
      window.removeEventListener("pointermove", onPointerMove);
      window.removeEventListener("pointerdown", onPointerDown);
      window.removeEventListener("pointerup", onPointerUp);
      window.removeEventListener("blur", onPointerUp);
      window.removeEventListener("wheel", onWheel);
      document.removeEventListener("visibilitychange", onVis);
    };
  }, [enabled, fineDesktop]);

  if (!enabled || !fineDesktop) return null;

  return (
    <canvas
      ref={canvasRef}
      aria-hidden="true"
      className="pointer-events-none fixed inset-0 z-40 hidden lg:block"
    />
  );
}
