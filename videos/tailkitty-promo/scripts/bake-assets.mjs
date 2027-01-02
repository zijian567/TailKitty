#!/usr/bin/env node
/**
 * Deterministic Offline Asset Baker for TailKitty HyperFrames Promo Video
 * - Instantiates real desktop Rust `paw_wasm.wasm` (`paw-core` + `paw-render` + `paw-audio`)
 * - Renders 2x Retina lossless RGBA PNG horizontal sprite strips into `assets/sprites/`
 * - Synthesizes authentic 44.1 kHz WAV sound effects from `paw-audio/src/dsp.rs` into `assets/audio/`
 * - Synthesizes a warm, cheerful 30.0s 108-BPM tactile marimba & felt-piano stereo WAV bed (`bgm-tactile.wav`)
 */

import fs from "node:fs";
import path from "node:path";
import zlib from "node:zlib";
import { fileURLToPath } from "node:url";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const PROJECT_ROOT = path.resolve(__dirname, "..");
const WASM_PATH = path.resolve(PROJECT_ROOT, "../../website/public/wasm/paw_wasm.wasm");
const SPRITES_DIR = path.join(PROJECT_ROOT, "assets/sprites");
const AUDIO_DIR = path.join(PROJECT_ROOT, "assets/audio");

fs.mkdirSync(SPRITES_DIR, { recursive: true });
fs.mkdirSync(AUDIO_DIR, { recursive: true });

// ---------------------------------------------------------------------------
// 1. Minimal Standard RGBA PNG Encoder (pure Node `zlib`, 0 external deps)
// ---------------------------------------------------------------------------
const CRC_TABLE = new Uint32Array(256);
for (let n = 0; n < 256; n++) {
  let c = n;
  for (let k = 0; k < 8; k++) {
    c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
  }
  CRC_TABLE[n] = c >>> 0;
}

function crc32(buf) {
  let c = 0xffffffff;
  for (let i = 0; i < buf.length; i++) {
    c = CRC_TABLE[(c ^ buf[i]) & 0xff] ^ (c >>> 8);
  }
  return (c ^ 0xffffffff) >>> 0;
}

function pngChunk(typeStr, dataBuf) {
  const typeBuf = Buffer.from(typeStr, "ascii");
  const lenBuf = Buffer.alloc(4);
  lenBuf.writeUInt32BE(dataBuf.length, 0);
  const crcInput = Buffer.concat([typeBuf, dataBuf]);
  const crcBuf = Buffer.alloc(4);
  crcBuf.writeUInt32BE(crc32(crcInput), 0);
  return Buffer.concat([lenBuf, typeBuf, dataBuf, crcBuf]);
}

function encodeRgbaPng(width, height, rgba) {
  const stride = width * 4;
  const raw = Buffer.alloc((stride + 1) * height);
  for (let y = 0; y < height; y++) {
    const rowOff = y * (stride + 1);
    raw[rowOff] = 0; // filter type 0 (None)
    Buffer.from(rgba.buffer, rgba.byteOffset + y * stride, stride).copy(raw, rowOff + 1);
  }
  const compressed = zlib.deflateSync(raw, { level: 6 });

  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(width, 0);
  ihdr.writeUInt32BE(height, 4);
  ihdr[8] = 8; // bit depth 8
  ihdr[9] = 6; // color type 6 = RGBA
  ihdr[10] = 0;
  ihdr[11] = 0;
  ihdr[12] = 0;

  return Buffer.concat([
    Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]),
    pngChunk("IHDR", ihdr),
    pngChunk("IDAT", compressed),
    pngChunk("IEND", Buffer.alloc(0)),
  ]);
}

// ---------------------------------------------------------------------------
// 2. 16-bit PCM WAV Encoder (Mono & Stereo)
// ---------------------------------------------------------------------------
function encodeWavMono(samplesF32, sampleRate, gain = 0.92) {
  const numSamples = samplesF32.length;
  const dataBytes = numSamples * 2;
  const buf = Buffer.alloc(44 + dataBytes);
  buf.write("RIFF", 0, "ascii");
  buf.writeUInt32LE(36 + dataBytes, 4);
  buf.write("WAVE", 8, "ascii");
  buf.write("fmt ", 12, "ascii");
  buf.writeUInt32LE(16, 16);
  buf.writeUInt16LE(1, 20); // PCM
  buf.writeUInt16LE(1, 22); // 1 channel
  buf.writeUInt32LE(sampleRate, 24);
  buf.writeUInt32LE(sampleRate * 2, 28);
  buf.writeUInt16LE(2, 32);
  buf.writeUInt16LE(16, 34);
  buf.write("data", 36, "ascii");
  buf.writeUInt32LE(dataBytes, 40);

  let peak = 0.001;
  for (let i = 0; i < numSamples; i++) {
    const a = Math.abs(samplesF32[i]);
    if (a > peak) peak = a;
  }
  const norm = peak > 0.98 ? gain / peak : gain;

  for (let i = 0; i < numSamples; i++) {
    const s = Math.max(-1, Math.min(1, samplesF32[i] * norm));
    buf.writeInt16LE(Math.round(s * 32767), 44 + i * 2);
  }
  return buf;
}

function encodeWavStereo(leftF32, rightF32, sampleRate) {
  const numSamples = leftF32.length;
  const dataBytes = numSamples * 4;
  const buf = Buffer.alloc(44 + dataBytes);
  buf.write("RIFF", 0, "ascii");
  buf.writeUInt32LE(36 + dataBytes, 4);
  buf.write("WAVE", 8, "ascii");
  buf.write("fmt ", 12, "ascii");
  buf.writeUInt32LE(16, 16);
  buf.writeUInt16LE(1, 20); // PCM
  buf.writeUInt16LE(2, 22); // 2 channels
  buf.writeUInt32LE(sampleRate, 24);
  buf.writeUInt32LE(sampleRate * 4, 28);
  buf.writeUInt16LE(4, 32);
  buf.writeUInt16LE(16, 34);
  buf.write("data", 36, "ascii");
  buf.writeUInt32LE(dataBytes, 40);

  for (let i = 0; i < numSamples; i++) {
    const l = Math.max(-1, Math.min(1, leftF32[i]));
    const r = Math.max(-1, Math.min(1, rightF32[i]));
    buf.writeInt16LE(Math.round(l * 32767), 44 + i * 4);
    buf.writeInt16LE(Math.round(r * 32767), 44 + i * 4 + 2);
  }
  return buf;
}

// ---------------------------------------------------------------------------
// 3. Instantiate Real `paw_wasm.wasm`
// ---------------------------------------------------------------------------
const wasmBytes = fs.readFileSync(WASM_PATH);
const { instance } = await WebAssembly.instantiate(wasmBytes, {});
const wasm = instance.exports;

const DEFAULT_COL = 0xffffffff;
const DIR_DESKTOP = 255;
const DIR_LEFT = 3;

const SPRITE_JOBS = [
  // Scene 1 & 5 Hero / Finale cats
  { name: "black-idle", sp: 0, p: DEFAULT_COL, e: DEFAULT_COL, clip: 0, dir: DIR_DESKTOP, frames: 16, w: 260, h: 220, scale: 1.32, bones: 0 },
  { name: "black-meow", sp: 0, p: DEFAULT_COL, e: DEFAULT_COL, clip: 14, dir: DIR_DESKTOP, frames: 20, w: 260, h: 220, scale: 1.32, bones: 0 },
  { name: "orange-idle", sp: 1, p: DEFAULT_COL, e: DEFAULT_COL, clip: 0, dir: DIR_DESKTOP, frames: 16, w: 240, h: 204, scale: 1.20, bones: 0 },
  { name: "cow-idle", sp: 2, p: DEFAULT_COL, e: DEFAULT_COL, clip: 0, dir: DIR_DESKTOP, frames: 16, w: 240, h: 204, scale: 1.20, bones: 0 },
  { name: "cow-meow", sp: 2, p: DEFAULT_COL, e: DEFAULT_COL, clip: 14, dir: DIR_DESKTOP, frames: 20, w: 240, h: 204, scale: 1.20, bones: 0 },

  // Scene 2: 4 Core Reactions
  { name: "orange-left-paw", sp: 1, p: DEFAULT_COL, e: DEFAULT_COL, clip: 8, dir: DIR_DESKTOP, frames: 16, w: 220, h: 188, scale: 1.06, bones: 0 },
  { name: "black-roll", sp: 0, p: DEFAULT_COL, e: DEFAULT_COL, clip: 15, dir: DIR_DESKTOP, frames: 16, w: 220, h: 188, scale: 1.06, bones: 0 },
  { name: "cow-both-paws", sp: 2, p: DEFAULT_COL, e: DEFAULT_COL, clip: 10, dir: DIR_DESKTOP, frames: 16, w: 220, h: 188, scale: 1.06, bones: 0 },
  { name: "cow-purr", sp: 2, p: DEFAULT_COL, e: DEFAULT_COL, clip: 12, dir: DIR_DESKTOP, frames: 20, w: 220, h: 188, scale: 1.06, bones: 0 },

  // Scene 3: 3 Cats & Live Swatch Morphs
  { name: "black-walk", sp: 0, p: DEFAULT_COL, e: DEFAULT_COL, clip: 1, dir: DIR_DESKTOP, frames: 16, w: 220, h: 186, scale: 1.05, bones: 0 },
  { name: "black-sakura-walk", sp: 0, p: 0xe9a8b8, e: 0x2f2430, clip: 1, dir: DIR_DESKTOP, frames: 16, w: 220, h: 186, scale: 1.05, bones: 0 },
  { name: "orange-walk", sp: 1, p: DEFAULT_COL, e: DEFAULT_COL, clip: 1, dir: DIR_DESKTOP, frames: 16, w: 220, h: 186, scale: 1.05, bones: 0 },
  { name: "orange-honey-walk", sp: 1, p: 0xf7ba56, e: 0x385c75, clip: 1, dir: DIR_DESKTOP, frames: 16, w: 220, h: 186, scale: 1.05, bones: 0 },
  { name: "cow-walk", sp: 2, p: DEFAULT_COL, e: DEFAULT_COL, clip: 1, dir: DIR_DESKTOP, frames: 16, w: 220, h: 186, scale: 1.05, bones: 0 },
  { name: "cow-slate-walk", sp: 2, p: 0x404653, e: 0x8abfde, clip: 1, dir: DIR_DESKTOP, frames: 16, w: 220, h: 186, scale: 1.05, bones: 0 },

  // Scene 4: 2.5D Procedural Rig Inspector (clean vs bones in exact phase lock!)
  { name: "sheet-walk-clean", sp: 1, p: DEFAULT_COL, e: DEFAULT_COL, clip: 1, dir: DIR_LEFT, frames: 16, w: 300, h: 254, scale: 1.38, bones: 0 },
  { name: "sheet-walk-bones", sp: 1, p: DEFAULT_COL, e: DEFAULT_COL, clip: 1, dir: DIR_LEFT, frames: 16, w: 300, h: 254, scale: 1.38, bones: 1 },
];

const DPR = 2.0;

for (const job of SPRITE_JOBS) {
  const fw = Math.round(job.w * DPR);
  const fh = Math.round(job.h * DPR);
  const totalW = fw * job.frames;
  const atlas = new Uint8Array(totalW * fh * 4);

  for (let i = 0; i < job.frames; i++) {
    const phase = i / job.frames;
    const ptr = wasm.clip_render(
      job.sp,
      job.p,
      job.e,
      job.clip,
      job.dir,
      phase,
      job.bones,
      0,
      job.w,
      job.h,
      DPR,
      job.scale,
    );
    const bw = wasm.clip_buf_width();
    const bh = wasm.clip_buf_height();
    const frameBytes = new Uint8Array(wasm.memory.buffer, ptr, bw * bh * 4);

    for (let y = 0; y < fh; y++) {
      const srcOff = y * bw * 4;
      const dstOff = (y * totalW + i * fw) * 4;
      atlas.set(frameBytes.subarray(srcOff, srcOff + fw * 4), dstOff);
    }
  }

  const outPath = path.join(SPRITES_DIR, `${job.name}.png`);
  fs.writeFileSync(outPath, encodeRgbaPng(totalW, fh, atlas));
  console.log(`[sprite] ${job.name}.png (${totalW}x${fh}, ${job.frames}f)`);
}

// Bake static 8-frame sprite strip (`sheet-strip-8f.png`) for Scene 4 bottom inspector
{
  const ptr = wasm.strip_render(1, DEFAULT_COL, DEFAULT_COL, 1, DIR_LEFT, 1, 8, 8, 104, 110, 2.0, 0.56);
  const bw = wasm.clip_buf_width();
  const bh = wasm.clip_buf_height();
  const bytes = new Uint8Array(wasm.memory.buffer, ptr, bw * bh * 4);
  const copy = new Uint8Array(bytes.length);
  copy.set(bytes);
  fs.writeFileSync(path.join(SPRITES_DIR, "sheet-strip-8f.png"), encodeRgbaPng(bw, bh, copy));
  console.log(`[sprite] sheet-strip-8f.png (${bw}x${bh})`);
}

// ---------------------------------------------------------------------------
// 4. Bake Authentic Rust `paw-audio/src/dsp.rs` Offline Sound Effects
// ---------------------------------------------------------------------------
const SR = 44100;
const SFX_JOBS = [
  { name: "sfx-paw-left", code: 0, sp: 0, gain: 0.85 },
  { name: "sfx-paw-both", code: 2, sp: 2, gain: 0.88 },
  { name: "sfx-roll", code: 3, sp: 1, gain: 0.85 },
  { name: "sfx-yarn", code: 4, sp: 2, gain: 0.86 },
  { name: "sfx-meow-black", code: 6, sp: 0, gain: 0.88 },
  { name: "sfx-meow-orange", code: 6, sp: 1, gain: 0.88 },
  { name: "sfx-meow-cow", code: 6, sp: 2, gain: 0.88 },
  { name: "sfx-purr", code: 8, sp: 2, gain: 0.85 },
];

for (const sfx of SFX_JOBS) {
  const ptr = wasm.synth_render_event(sfx.code, sfx.sp, SR);
  const len = wasm.synth_pcm_len();
  const pcm = new Float32Array(wasm.memory.buffer, ptr, len);
  const copy = new Float32Array(len);
  copy.set(pcm);
  const outPath = path.join(AUDIO_DIR, `${sfx.name}.wav`);
  fs.writeFileSync(outPath, encodeWavMono(copy, SR, sfx.gain));
  console.log(`[audio]  ${sfx.name}.wav (${(len / SR).toFixed(2)}s)`);
}

// ---------------------------------------------------------------------------
// 5. Synthesize Warm Tactile Acoustic Marimba & Rhodes Groove (`30.0s`)
// ---------------------------------------------------------------------------
{
  const durSec = 30.0;
  const totalSamples = Math.floor(durSec * SR);
  const left = new Float32Array(totalSamples);
  const right = new Float32Array(totalSamples);

  const bpm = 112;
  const beatSec = 60 / bpm; // 0.5357s
  const stepSec = beatSec / 2; // eighth-note grid

  const midiToHz = (m) => 440 * Math.pow(2, (m - 69) / 12);

  // Warm indie Mac-app progression: Fmaj9 -> Em7 -> Dm9 -> Cmaj9 (2 bars cycle)
  const CHORDS = [
    { bass: 41, notes: [60, 64, 65, 69, 72] }, // Fmaj9
    { bass: 40, notes: [59, 62, 64, 67, 71] }, // Em7
    { bass: 38, notes: [57, 60, 62, 65, 69] }, // Dm9
    { bass: 36, notes: [55, 59, 60, 64, 67] }, // Cmaj9
  ];

  function addMarimbaNote(startSec, midi, amp, pan = 0) {
    const startIdx = Math.floor(startSec * SR);
    if (startIdx >= totalSamples) return;
    const freq = midiToHz(midi);
    const noteLen = Math.min(Math.floor(0.65 * SR), totalSamples - startIdx);
    const lGain = amp * Math.sqrt(0.5 * (1 - pan));
    const rGain = amp * Math.sqrt(0.5 * (1 + pan));

    for (let i = 0; i < noteLen; i++) {
      const t = i / SR;
      const att = Math.min(1, t / 0.004);
      // Warm wooden fundamental + fast-decaying 4th harmonic mallet overtone
      const body = Math.sin(2 * Math.PI * freq * t) * Math.exp(-t * 6.2);
      const mallet = Math.sin(2 * Math.PI * freq * 3.98 * t) * 0.24 * Math.exp(-t * 28.0);
      const oct = Math.sin(2 * Math.PI * freq * 2.0 * t) * 0.11 * Math.exp(-t * 12.5);
      const sig = att * (body + mallet + oct);
      left[startIdx + i] += sig * lGain;
      right[startIdx + i] += sig * rGain;
    }
  }

  function addWarmBass(startSec, dur, midi, amp) {
    const startIdx = Math.floor(startSec * SR);
    if (startIdx >= totalSamples) return;
    const freq = midiToHz(midi);
    const len = Math.min(Math.floor(dur * SR), totalSamples - startIdx);
    for (let i = 0; i < len; i++) {
      const t = i / SR;
      const att = Math.min(1, t / 0.014);
      const rel = t > dur - 0.06 ? Math.max(0, (dur - t) / 0.06) : 1;
      const sig =
        att *
        rel *
        amp *
        Math.exp(-t * 2.1) *
        (Math.sin(2 * Math.PI * freq * t) * 0.82 +
          Math.sin(2 * Math.PI * freq * 2 * t) * 0.18);
      left[startIdx + i] += sig;
      right[startIdx + i] += sig;
    }
  }

  function addSoftBrush(startSec, amp, seedOffset) {
    const startIdx = Math.floor(startSec * SR);
    if (startIdx >= totalSamples) return;
    const len = Math.min(Math.floor(0.055 * SR), totalSamples - startIdx);
    let s = (0x9e3779b9 ^ seedOffset) >>> 0;
    let prev = 0;
    for (let i = 0; i < len; i++) {
      s = (Math.imul(s, 1664525) + 1013904223) >>> 0;
      const white = (s / 0x80000000) - 1.0;
      const hp = white - prev;
      prev = white * 0.86;
      const t = i / SR;
      const env = Math.min(1, t / 0.003) * Math.exp(-t * 58.0);
      const sig = hp * env * amp;
      left[startIdx + i] += sig * 0.9;
      right[startIdx + i] += sig * 1.1;
    }
  }

  const arpPattern = [0, 2, 4, 3, 1, 4, 2, 3];
  const totalSteps = Math.floor(28.2 / stepSec);

  for (let step = 0; step < totalSteps; step++) {
    const t = step * stepSec;
    const chordIdx = Math.floor(step / 4) % CHORDS.length;
    const chord = CHORDS[chordIdx];
    const subStep = step % 4;

    if (subStep === 0) {
      addWarmBass(t, stepSec * 3.7, chord.bass, 0.16);
      // Warm felt chord pad hit on downbeat
      addMarimbaNote(t, chord.notes[0], 0.065, -0.2);
      addMarimbaNote(t + 0.012, chord.notes[2], 0.06, 0.2);
    }

    const notePick = chord.notes[arpPattern[step % arpPattern.length]];
    const pan = ((step % 5) - 2) * 0.22;
    const vel = subStep % 2 === 0 ? 0.105 : 0.072;
    addMarimbaNote(t, notePick + (step % 8 === 6 ? 12 : 0), vel, pan);

    if (step % 2 === 1) {
      addSoftBrush(t, 0.022, step * 97);
    }
  }

  // Final warm resolving Fmaj9 chord at 28.2s -> 29.85s
  const endT = totalSteps * stepSec;
  addWarmBass(endT, 1.55, 41, 0.17);
  [60, 64, 67, 69, 76].forEach((n, idx) => {
    addMarimbaNote(endT + idx * 0.032, n, 0.095, (idx - 2) * 0.2);
  });

  // Master gentle stereo air & clean fade-in / fade-out envelope (headroom under cat SFX)
  for (let i = 0; i < totalSamples; i++) {
    const t = i / SR;
    const fadeIn = Math.min(1, t / 0.35);
    const fadeOut = t > 28.9 ? Math.max(0, (29.95 - t) / 1.05) : 1;
    const env = fadeIn * fadeOut * 0.72;
    left[i] *= env;
    right[i] *= env;
  }

  const bgmPath = path.join(AUDIO_DIR, "bgm-tactile.wav");
  fs.writeFileSync(bgmPath, encodeWavStereo(left, right, SR));
  console.log(`[audio]  bgm-tactile.wav (${durSec.toFixed(1)}s stereo)`);
}
