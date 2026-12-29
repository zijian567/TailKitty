import {
  getLoadedPawWasm,
  loadPawWasm,
  soundItemToEventCode,
  speciesToIdx,
} from "./paw-wasm";
import type { SoundItemId, SpeciesId } from "./tailkitty-data";

export interface MixerState {
  masterEnabled: boolean;
  masterVolume: number; // 0..100
  actionGroupEnabled: boolean;
  actionGroupVolume: number; // 0..100
  speciesGroupEnabled: boolean;
  speciesGroupVolume: number; // 0..100
  items: Record<
    SoundItemId,
    {
      enabled: boolean;
      volume: number; // 0..100
    }
  >;
}

export const DEFAULT_MIXER_STATE: MixerState = {
  masterEnabled: true,
  masterVolume: 75,
  actionGroupEnabled: true,
  actionGroupVolume: 80,
  speciesGroupEnabled: true,
  speciesGroupVolume: 90,
  items: {
    click: { enabled: true, volume: 85 },
    scroll: { enabled: true, volume: 75 },
    drag: { enabled: true, volume: 70 },
    meow: { enabled: true, volume: 90 },
    purr: { enabled: true, volume: 85 },
    dizzy: { enabled: true, volume: 80 },
  },
};

export function isActionSound(id: SoundItemId): boolean {
  return id === "click" || id === "scroll" || id === "drag";
}

/**
 * TailKitty's authentic 3-level multiplicative volume:
 * Master * Group * Item.
 * When `audition` is true, mute switches are bypassed while 0% on any layer stays silent.
 */
export function computeEffectiveVolume(
  mixer: MixerState,
  item: SoundItemId,
  audition = false,
): number {
  const action = isActionSound(item);
  const groupEnabled = action
    ? mixer.actionGroupEnabled
    : mixer.speciesGroupEnabled;
  const groupVolume = action
    ? mixer.actionGroupVolume
    : mixer.speciesGroupVolume;
  const itemState = mixer.items[item];

  if (!audition) {
    if (!mixer.masterEnabled || !groupEnabled || !itemState.enabled) {
      return 0;
    }
  }

  return (
    (mixer.masterVolume / 100) *
    (groupVolume / 100) *
    (itemState.volume / 100)
  );
}

/**
 * Plays bit-identical PCM audio synthesized by TailKitty's real Rust
 * `paw-audio/src/dsp.rs` (`SynthEngine`) compiled inside `paw_wasm.wasm`.
 */
class TailKittyWasmAudioPlayer {
  private ctx: AudioContext | null = null;
  private activeSource: AudioBufferSourceNode | null = null;

  private ensureContext(): AudioContext | null {
    if (typeof window === "undefined") return null;
    const AudioCtx =
      window.AudioContext ||
      (window as unknown as { webkitAudioContext?: typeof AudioContext })
        .webkitAudioContext;
    if (!AudioCtx) return null;
    if (!this.ctx) {
      this.ctx = new AudioCtx();
    }
    if (this.ctx.state === "suspended") {
      this.ctx.resume().catch(() => {});
    }
    return this.ctx;
  }

  public stopActive(): void {
    if (this.activeSource) {
      try {
        this.activeSource.stop();
        this.activeSource.disconnect();
      } catch {
        // already stopped
      }
      this.activeSource = null;
    }
  }

  public playEventCode(
    eventCode: number,
    gainLevel: number,
    speciesId: SpeciesId,
    replacePrevious = false,
  ): void {
    if (gainLevel <= 0.001) return;
    const ctx = this.ensureContext();
    if (!ctx) return;

    const run = (wasm: NonNullable<ReturnType<typeof getLoadedPawWasm>>) => {
      const sr = Math.round(ctx.sampleRate);
      const ptr = wasm.synth_render_event(
        eventCode,
        speciesToIdx(speciesId),
        sr,
      );
      const len = wasm.synth_pcm_len();
      if (len <= 0 || ptr <= 0) return;

      const pcmView = new Float32Array(wasm.memory.buffer, ptr, len);
      const buffer = ctx.createBuffer(1, len, sr);
      buffer.getChannelData(0).set(pcmView);

      if (replacePrevious) {
        this.stopActive();
      }

      const src = ctx.createBufferSource();
      src.buffer = buffer;
      const gain = ctx.createGain();
      gain.gain.setValueAtTime(Math.min(1, Math.max(0, gainLevel)), ctx.currentTime);
      src.connect(gain).connect(ctx.destination);
      src.start();
      if (replacePrevious) {
        this.activeSource = src;
        src.onended = () => {
          if (this.activeSource === src) {
            this.activeSource = null;
          }
        };
      }
    };

    const loaded = getLoadedPawWasm();
    if (loaded) {
      run(loaded);
    } else {
      loadPawWasm()
        .then(run)
        .catch(() => {});
    }
  }

  public play(
    kind: SoundItemId,
    gainLevel: number,
    speciesId: SpeciesId,
    replacePrevious = true,
  ): void {
    this.playEventCode(
      soundItemToEventCode(kind),
      gainLevel,
      speciesId,
      replacePrevious,
    );
  }
}

export const audioSynth = new TailKittyWasmAudioPlayer();
