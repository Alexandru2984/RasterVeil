# Frame Animation Timeline & Animated GIF Export

This page documents item 15 of [the parity roadmap](../photoshop-parity.md).

| Part | Code |
|---|---|
| Document model (`Timeline`, `AnimationFrame`, `FrameLayerState`) | `crates/engine-document/src/timeline.rs` |
| Undo/redo history & COW snapshot cloning | `crates/engine-document/src/{document.rs,history.rs}` |
| Frame commands, tweening & Make Frames From Layers | `crates/engine-tools/src/timeline.rs` |
| Multi-frame GIF89a encoder | `crates/engine-codecs/src/lib.rs` (`encode_animated_gif`) |
| `.rvl` project persistence (format 1.4) | `crates/engine-project/src/lib.rs` |
| WASM commands & offscreen frame export | `crates/engine-wasm/src/{commands.rs,host.rs,info.rs}` |
| Bottom Timeline dock & Export As integration | `apps/web/src/panels/TimelinePanel.tsx`, `apps/web/src/dialogs/DocumentDialogs.tsx` |

## Data model

Each document carries an undoable `Timeline` storing up to 500 `AnimationFrame`s, the active frame id, and the loop count (`0` = forever, `1` = once, `N >= 2` = repeat `N` times). Every frame stores its duration (`10–60 000 ms`) and a snapshot of each layer's visibility, opacity and top-left content position.

Switching to another frame automatically saves any visibility, opacity or position edits made while the previous frame was active, matching Photoshop's Frame Animation panel.

## Tweening and Make Frames From Layers

- **Tween frames**: inserts `1–100` intermediate frames between two selected frames, linearly interpolating layer opacity and/or pixel position (`t = step / (count + 1)`) for every layer present in both endpoints in a single undoable step.
- **Make Frames From Layers**: creates one frame per root layer with only that layer visible, making quick flipbook animations from layered artwork.

## Animated GIF export

Exporting an animated GIF (`Export GIF…` in the Timeline panel, or `File ▸ Export As… ▸ GIF` with **Export all animation frames** enabled) renders every frame on a copy-on-write snapshot (`Document::clone_snapshot`) so the user's live document and undo stack are never mutated. Each frame is quantized to a 256-color palette (NeuQuant via `gif 0.14`) with centisecond delays, `Background` disposal and the configured Netscape loop extension.

## Persistence

`.rvl` format 1.4 saves and restores the complete timeline (frames, delays, per-layer states, active frame and loop count) while remaining backward-compatible with `.rvl` 1.0–1.3 files.
