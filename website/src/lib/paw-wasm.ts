import type {
  ClipId,
  Direction8,
  SoundItemId,
  SpeciesId,
} from "./tailkitty-data";

export type ActionTriggerId =
  | "move"
  | "left-click"
  | "right-click"
  | "middle-click"
  | "drag-yarn"
  | "load"
  | "scroll"
  | "volume"
  | "shake-gently"
  | "shake-hard"
  | "rest";

export interface PawWasmExports {
  memory: WebAssembly.Memory;

  preview_slot_alloc(seed: number): number;
  preview_slot_free(slotIdx: number): void;
  preview_slot_render(
    slotIdx: number,
    speciesIdx: number,
    primaryRgb: number,
    eyeRgb: number,
    clipIdx: number,
    dirIdx: number,
    dtSec: number,
    speed: number,
    showBones: number,
    logicalW: number,
    logicalH: number,
    dpr: number,
    scaleMult: number,
  ): number;
  preview_last_phase(): number;

  clip_render(
    speciesIdx: number,
    primaryRgb: number,
    eyeRgb: number,
    clipIdx: number,
    dirIdx: number,
    phase: number,
    showBones: number,
    headOnly: number,
    logicalW: number,
    logicalH: number,
    dpr: number,
    scaleMult: number,
  ): number;
  strip_render(
    speciesIdx: number,
    primaryRgb: number,
    eyeRgb: number,
    clipIdx: number,
    dirIdx: number,
    showBones: number,
    sampleCount: number,
    cols: number,
    cellW: number,
    cellH: number,
    dpr: number,
    scaleMult: number,
  ): number;
  clip_buf_width(): number;
  clip_buf_height(): number;
  clip_buf_len(): number;

  pg_set_stage_insets(
    top: number,
    right: number,
    bottom: number,
    left: number,
  ): void;
  pg_init(width: number, height: number, dpr: number, nowMs: number): void;
  pg_init_ambient(width: number, height: number, dpr: number, nowMs: number): void;
  pg_resize(width: number, height: number, dpr: number, nowMs: number): void;
  pg_set_appearance(
    speciesIdx: number,
    primaryRgb: number,
    eyeRgb: number,
    sizeScale: number,
    showBones: number,
  ): void;
  pg_set_hover_shrink(shrink: number): void;
  pg_hit_test_yarn(x: number, y: number): number;
  pg_hit_test_cat(x: number, y: number): number;
  pg_pointer_down(button: number, x: number, y: number, nowMs: number): number;
  pg_pointer_move(x: number, y: number, nowMs: number): void;
  pg_pointer_up(nowMs: number): void;
  pg_file_drag_start(x: number, y: number, nowMs: number): void;
  pg_file_drag_move(x: number, y: number, nowMs: number): void;
  pg_file_drag_end(): void;
  pg_scroll(deltaY: number, nowMs: number): void;
  pg_trigger_dock_action(
    actionIdx: number,
    anchorX: number,
    anchorY: number,
    nowMs: number,
  ): void;
  pg_step_and_render(dtSec: number, nowMs: number, drawYarn: number): number;
  pg_pixel_width(): number;
  pg_pixel_height(): number;
  pg_live_action_id(nowMs: number): number;
  pg_pop_sound_event(): number;

  synth_render_event(
    eventCode: number,
    speciesIdx: number,
    sampleRate: number,
  ): number;
  synth_pcm_len(): number;
}

export const USE_DEFAULT_COLOR = 0xffffffff;
export const DIR_DESKTOP_DEFAULT = 255;

let wasmPromise: Promise<PawWasmExports> | null = null;
let wasmCached: PawWasmExports | null = null;

export function getLoadedPawWasm(): PawWasmExports | null {
  return wasmCached;
}

export function loadPawWasm(): Promise<PawWasmExports> {
  if (wasmCached) return Promise.resolve(wasmCached);
  if (wasmPromise) return wasmPromise;

  wasmPromise = (async () => {
    const resp = await fetch("/wasm/paw_wasm.wasm?v=2.0.7");
    if (!resp.ok) {
      wasmPromise = null;
      throw new Error(`Failed to fetch paw_wasm.wasm: HTTP ${resp.status}`);
    }
    let result: WebAssembly.WebAssemblyInstantiatedSource;
    if (
      typeof WebAssembly.instantiateStreaming === "function" &&
      resp.headers.get("content-type")?.includes("application/wasm")
    ) {
      result = await WebAssembly.instantiateStreaming(resp, {});
    } else {
      const bytes = await resp.arrayBuffer();
      result = await WebAssembly.instantiate(bytes, {});
    }
    const exports = result.instance.exports as unknown as PawWasmExports;
    wasmCached = exports;
    return exports;
  })();

  return wasmPromise;
}

// Eagerly kick off WASM compilation in the browser to eliminate first-paint thumbnail flashes
if (typeof window !== "undefined") {
  void loadPawWasm().catch(() => {});
}

export function hexToRgbU32(hex?: string | null): number {
  if (!hex) return USE_DEFAULT_COLOR;
  const clean = hex.trim().replace(/^#/, "");
  if (clean.length !== 6) return USE_DEFAULT_COLOR;
  const num = Number.parseInt(clean, 16);
  return Number.isFinite(num) ? num & 0xffffff : USE_DEFAULT_COLOR;
}

export function speciesToIdx(id: SpeciesId): number {
  if (id === "orange-cat") return 1;
  if (id === "cow-cat") return 2;
  return 0;
}

const CLIP_ORDER: ClipId[] = [
  "idle",
  "walk",
  "run",
  "sit",
  "loading",
  "lie-down",
  "sleep",
  "wake-up",
  "left-paw",
  "right-paw",
  "both-paws",
  "spin-and-fall",
  "purr-and-turn",
  "stretch",
  "meow",
  "roll",
];

export function clipToIdx(clip: ClipId): number {
  const idx = CLIP_ORDER.indexOf(clip);
  return idx >= 0 ? idx : 0;
}

export function idxToClip(idx: number): ClipId {
  return CLIP_ORDER[idx] ?? "idle";
}

const DIR_ORDER: Direction8[] = [
  "up-left",
  "up",
  "up-right",
  "left",
  "right",
  "down-left",
  "down",
  "down-right",
];

export function dirToIdx(dir?: Direction8 | "desktop"): number {
  if (!dir || dir === "desktop") return DIR_DESKTOP_DEFAULT;
  const idx = DIR_ORDER.indexOf(dir);
  return idx >= 0 ? idx : DIR_DESKTOP_DEFAULT;
}

export function idxToDir(idx: number): Direction8 {
  return DIR_ORDER[idx] ?? "down-right";
}

export const ACTION_ORDER: ActionTriggerId[] = [
  "move",
  "left-click",
  "right-click",
  "middle-click",
  "drag-yarn",
  "load",
  "scroll",
  "volume",
  "shake-gently",
  "shake-hard",
  "rest",
];

export function actionToIdx(action: ActionTriggerId): number {
  const idx = ACTION_ORDER.indexOf(action);
  return idx >= 0 ? idx : 0;
}

export function idxToAction(idx: number): ActionTriggerId {
  return ACTION_ORDER[idx] ?? "move";
}

export function soundItemToEventCode(kind: SoundItemId): number {
  switch (kind) {
    case "click":
      return 0;
    case "scroll":
      return 3;
    case "drag":
      return 4;
    case "meow":
      return 6;
    case "purr":
      return 8;
    case "dizzy":
      return 9;
  }
}

export function eventCodeToSoundItem(code: number): SoundItemId {
  switch (code) {
    case 0:
    case 1:
    case 2:
      return "click";
    case 3:
      return "scroll";
    case 4:
    case 5:
      return "drag";
    case 6:
    case 7:
      return "meow";
    case 8:
      return "purr";
    case 9:
      return "dizzy";
    default:
      return "meow";
  }
}

const imageDataCache = new WeakMap<CanvasRenderingContext2D, ImageData>();

export function blitWasmRgbaToCanvas(
  ctx: CanvasRenderingContext2D,
  memory: WebAssembly.Memory,
  ptr: number,
  width: number,
  height: number,
): void {
  if (width <= 0 || height <= 0 || ptr <= 0) return;
  const byteLen = width * height * 4;
  if (ptr + byteLen > memory.buffer.byteLength) return;
  const src = new Uint8ClampedArray(memory.buffer, ptr, byteLen);
  let imgData = imageDataCache.get(ctx);
  if (!imgData || imgData.width !== width || imgData.height !== height) {
    imgData = ctx.createImageData(width, height);
    imageDataCache.set(ctx, imgData);
  }
  imgData.data.set(src);
  ctx.putImageData(imgData, 0, 0);
}
