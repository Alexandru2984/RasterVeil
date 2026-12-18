# Puppet Warp, Perspective Warp, Content-Aware Scale and Content-Aware Move

Implementation:
- Puppet Warp (ARAP mesh deformation): `crates/engine-tools/src/puppet.rs`;
- Perspective Warp (multi-plane homographies): `crates/engine-tools/src/perspective_warp.rs`;
- Content-Aware Scale (forward-energy seam carving): `crates/engine-tools/src/seam_carve.rs`;
- Content-Aware Move / Extend: `crates/engine-tools/src/retouch.rs` (`content_aware_move`);
- WASM commands: `crates/engine-wasm/src/commands.rs`, `crates/engine-wasm/src/host.rs`;
- Interactive tools and dialog: `apps/web/src/tools/warpTools.ts`, `apps/web/src/tools/retouch.ts`, `apps/web/src/dialogs/WarpDialogs.tsx`.

## Puppet Warp

`Edit ▸ Puppet Warp` deforms a raster layer by placing pins on an automatically generated triangular mesh covering the layer's opaque content (padded by `expansion`, up to 16 MP):

- **Mesh:** regular alternating-diagonal grid over opaque cells (density: Fewer / Normal / More, up to 36 × 36 cells). Empty exterior cells are excluded so limbs or cutouts bend without pulling empty space.
- **Solver:** 2D As-Rigid-As-Possible (ARAP) local-global optimization (Sorkine & Alexa 2007).
  - *Local step:* computes the exact closed-form closest 2D rotation $R_i \in SO(2)$ per vertex (or bounded similarity $s_i R_i$ with $s_i \in [0.35, 3.0]$ in **Distort** mode), blending in any explicit per-pin rotation.
  - *Global step:* solves the SPD graph Laplacian plus barycentric pin penalty terms via Jacobi-preconditioned conjugate gradient, warm-started across iterations.
  - A single pin translates and rotates rigidly without distortion. Disconnected components without pins stay fixed.
- **Pin depth and rasterization:** vertex depths are interpolated by inverse-distance weighting of pin depths; deformed triangles are scan-converted with a per-pixel Z-buffer so parts with higher pin depth render in front cleanly.

## Perspective Warp

`Edit ▸ Perspective Warp` follows a two-step **Layout → Warp** workflow on a raster layer (up to 32 convex quad planes, 16 MP):

- **Layout:** drag to draw quad planes over perspective faces; vertices dragged near existing vertices snap and share indices so adjacent planes stay glued along their seam.
- **Warp:** each plane solves an exact 8-DOF 2D projective homography $H_k$ (Gaussian elimination with partial pivoting). Pixels inside a deformed quad map back through $H_k^{-1}$; pixels outside all quads follow a smooth inverse-distance blend of the planes' inverse homographies, clamping behind-the-horizon points to transparency.
- **Straightening helpers:** **Vertical**, **Horizontal** and **Auto Level** iteratively snap edges within 35° of vertical or horizontal to their midpoint coordinate.

## Content-Aware Scale

`Edit ▸ Content-Aware Scale…` resizes a raster layer's content (up to 4 MP, max 8192 px per side) using forward-energy seam carving (Avidan & Shamir 2007; Rubinstein, Shamir & Avidan 2008):

- **Forward energy:** dynamic programming evaluates the edge energy introduced by joining newly adjacent pixels when a vertical seam is removed ($C_U, C_L, C_R$), plus a small gradient term and alpha weight so transparent margins carve first. Horizontal carving transposes the plane, carves vertically, and transposes back.
- **Enlargement:** selects the $k$ lowest-energy seams in passes capped at 50% of current width/height (mapping seam columns back to original coordinates) and inserts averaged pixels along those seams.
- **Protection:**
  - **Protect Alpha Channel:** reads any document alpha channel and adds strong energy weight where the channel is white.
  - **Protect Skin Tones:** classical YCbCr Gaussian skin likelihood (no ML) adds protection energy to skin regions.
- **Amount (0–100%):** splits the resize between seam carving (`amount`) and uniform resampling (`1 − amount`).

## Content-Aware Move

The **Content-Aware Move** tool (grouped under `J`) relocates or duplicates a selected region on a raster layer:

- **Move mode:** captures the selected object, fills the vacated hole (dilated by 1 px to clean edge fringe) with multiscale PatchMatch (`content_aware::complete`, avoiding sampling from the destination footprint when enough background exists), then places and blends the object at `(dx, dy)` and shifts the active selection with it.
- **Extend mode:** leaves the original selection intact and seamlessly blends a copy at `(dx, dy)`.
- **Structure (1–7):** controls boundary feathering passes (7 keeps the exact selection boundary; lower values soften the transition).
- **Color (0–10):** blends between direct placement (`0`) and full gradient-domain Poisson color adaptation (`10`).
- **Sample All Layers:** reads the visible composite when synthesizing fill for the vacated hole.

## Validation

- **Rust unit tests** (`crates/engine-tools`):
  - `puppet`: identity preservation, rigid upward bending + undo, and bi-directional Z-buffer pin-depth overlap ordering.
  - `perspective_warp`: exact 4-corner homography, two glued planes warping across a moved seam + undo, non-convex quad rejection.
  - `seam_carve`: shrinking preserves a high-contrast subject's exact width while carving flat background; enlargement with alpha-channel and skin protection + undo.
  - `retouch`: Content-Aware Move heals source stripes, relocates the object and selection, undoes cleanly, and Extend duplicates without removing the original.
- **Command test** (`crates/engine-wasm`, `warp_and_content_aware_commands`): exercises all four commands end to end through `EngineHost`.
- **Web unit tests** (`apps/web/src/tools/warpTools.test.ts`): vertical, horizontal and combined straightening of quad planes.
- **Browser tests** (`apps/web/e2e/warp.spec.ts`): Content-Aware Scale dialog preview & apply, Puppet Warp pin placement & drag, Perspective Warp Layout → Warp → Auto Level, and Content-Aware Move on a selection.

## Differences from Photoshop

- Puppet Warp does not support smart-filter non-destructive re-editing (it applies directly to a raster layer as one undo step) and uses a uniform grid rather than a constrained Delaunay boundary triangulation.
- Perspective Warp does not support keyboard edge-lock pinning (Shift-click an edge to lock it yellow); straightening is triggered with the Vertical / Horizontal / Auto Level buttons.
- Content-Aware Scale operates through a live-preview dialog rather than drag handles on the bounding box, and is capped at 4 MP.
- Content-Aware Move does not offer an intermediate transform-on-drop step (scale/rotate before committing); transform the moved selection afterwards with Free Transform if needed.
