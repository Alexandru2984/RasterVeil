# Actions and Batch

Implementation: `apps/web/src/automation/` (model, recorder, player, batch, ZIP writer), `apps/web/src/panels/ActionsPanel.tsx` and `apps/web/src/dialogs/ActionDialogs.tsx`.

An action is a list of steps. A step holds engine commands, the same JSON commands the editor sends to the engine (`packages/wasm-bridge/src/commands.ts`). Playing an action sends them again. The engine validates every command, so a step that no longer fits the document fails with the engine's message and stops the action.

## Recording

Every command goes through `execOn` (`apps/web/src/state/actions.ts`), which offers it to the recorder before it runs. While an action is recording, a command becomes a step when it adds a history state, or when it selects layers. Undo, redo and history jumps are never recorded. Toggling a group open or closed is not recorded either.

- **Dialogs with a live preview** (filters, adjustments, Camera Raw, Color Range, Select and Mask and others) run `preview-begin`, `preview-set`… and `preview-commit`. The recorder keeps the last previewed command and records it when the preview is committed. Cancelling records nothing.
- **Tool sessions** are brush strokes (`stroke-begin`, points, `stroke-end`), Quick Selection and Liquify. With *Allow Tool Recording* (in the panel menu), each session becomes one step holding all of its commands. The option is off by default, as in Photoshop.
- Commands run while an action plays are not recorded, so an action cannot record another action being played.

New steps go after the selected step, or at the end of the action.

## Layer and channel references

Commands name layers and alpha channels by id, and ids belong to one document. Before a command is stored, each id is replaced by a reference. Playback resolves the reference in the target document:

| Recorded id | Reference | Resolved to |
|---|---|---|
| The active layer | `{ "$layer": "active" }` | the active layer |
| The selected layers (an `ids` list equal to the selection) | `{ "$layer": "selected" }` | the selected layers |
| A layer made by an earlier step of the action | `{ "$layer": "created", "step", "index" }` | the layer that step made during this playback |
| Any other layer | `{ "$layer": "name", "name" }` | the first layer with that name |
| An alpha channel | `{ "$channel": "created", … }` or `{ "$channel": "name", … }` | as for layers |

A step "made" the layers and channels that exist after it and did not exist before, in panel order. If a referenced layer is missing, playback stops and names it.

Coordinates, sizes and colors are stored as recorded, in pixels. A rectangular selection or a crop therefore lands at the same pixel position in every image, as in Photoshop with pixel units.

## Playback

Play runs the selected action, from the selected step when one is selected. Steps that are turned off are skipped.

- **Stop steps** (Insert Stop…) show their message. With *Allow Continue* the action can go on; otherwise it stops, and Play on the next step resumes it.
- **Dialog toggle.** For filter and adjustment steps, the toggle opens the step's dialog during playback with the recorded settings. The dialog applies to the active layer, like any filter. Cancelling it stops the action.
- **Stop** in the panel stops after the current step.

Each command is one history state, so Undo steps back through a played action.

## Batch

File ▸ Automate ▸ Batch… plays an action on many images.

- **Source:** chosen files, a chosen folder (its image files), or the open documents. Files open without dialogs, so camera raw files keep their default rendering.
- **Destination:**
  - *ZIP archive*: one download. Entries are stored uncompressed, because the images are already compressed. The archive is built in memory, with at most 65 535 files and 4 GiB.
  - *Folder*: written with the File System Access API, so only in Chromium-based browsers. Automated tests do not cover it, because it needs the native folder picker.
  - *None*: leaves the documents open.
- **Output:** JPEG, PNG, WebP, TIFF or PSD, with an optional name suffix and optional conversion to sRGB. When names collide, the next one gets `-2`, `-3`…
- **Errors:** stop at the first one, or log them and go on.

Files the batch opened are closed after export. The open documents it processed stay open.

## Storage and files

Action sets are kept in the browser's `localStorage` (`rasterveil.actions`). They are not part of cloud projects. When storage is full, the editor says so once instead of failing silently.

*Save Actions…* writes a set as JSON (`{"format": "rasterveil-actions", "version": 1, "set": …}`). *Load Actions…* reads it back, checks its structure and gives every set, action and step a new id. References between steps follow the new ids. Photoshop `.atn` files are not read: their steps are Photoshop's own event descriptors, which do not map one to one onto RasterVeil's commands.

A new installation starts with three default actions: Soft Glow (layer), Sepia Toning (adjustment layers) and Flatten and Sharpen. Reset Default Actions in the panel menu restores them.

## Verification

- Unit tests (`apps/web/src/automation/steps.test.ts`) cover:
  - references to the active layer, the selection, created layers, names and channels, and their resolution in another document;
  - the recording rule;
  - set files, which round-trip with step references remapped and reject invalid input;
  - batch file names;
  - the ZIP writer (CRC-32 check value, headers, UTF-8 names).
- The end-to-end test `apps/web/e2e/actions.spec.ts` runs in Chromium, Firefox and WebKit. It:
  - records an action through a dialog and a shortcut, and plays it on another image;
  - turns off a step, plays a Stop step and a dialog toggle;
  - runs a batch from chosen files and from a folder into a ZIP, and checks the archive's entries;
  - saves, deletes and loads the set.
