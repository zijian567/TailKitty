# TailKitty Website — Design System (`DESIGN.md`)

> Modeled after [catcursor.space](https://www.catcursor.space/) & `play.catcursor.space`, powered live by TailKitty's real Rust `paw-core` + `paw-render` + `paw-audio/dsp.rs` compiled to WebAssembly.

## Core Tokens

- **Ground (`--ground`)**: `#eaeaea`
- **Paper Surface (`--paper`)**: `#f6f6f3`
- **Hover Dim (`--dim`)**: `#dcdcd9`
- **Divider (`--line`)**: `#d4d4d1` (`2px solid` on landing sections, `1px solid` on `#sheet`)
- **Primary Ink (`--ink`)**: `#050505`
- **Body Text (`--text`)**: `#4c4c4a`
- **Signature Amber (`--amber`)**: `#e9b53a` (hover `#dfa92c`, active `#d19c22`)
- **Yarn Accent (`--yarn`)**: `#d8573d`

## Typography & Geometry

- **Font**: `Figtree` (`500`, `700`) + `Noto Sans SC` + `IBM Plex Mono` (`tabular-nums`)
- **Hero H1**: `clamp(40px, 5.2vw, 62px)` / `1.04` / `-0.03em` / `700`
- **Hero Price / Free Stat**: `clamp(48px, 4.4vw, 64px)` / `0.92` / `-0.04em` / `700`
- **Card / Frame Radius**: `28px` (tour frames get `6px solid #f6f6f3` + `0 12px 36px rgba(0,0,0,0.11)`)
- **Pills**: `44px` tall (`22px` radius) for nav & toolbar controls; `56px` tall (`28px` radius) for primary hero CTAs
