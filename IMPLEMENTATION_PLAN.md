# Implementation plan

This plan has guided the build since the first commit. Progress against it is tracked in `IMPLEMENTATION_STATUS.md`, and the final state is summarized in `docs/FINAL_IMPLEMENTATION_REPORT.md`.

## Guiding constraints

- Classical algorithms only: no generative AI or machine learning.
- No fake functionality: anything shown in the UI works, and limitations are stated.
- Local first: images never leave the device without an explicit cloud save.
- No third-party analytics or telemetry.
- The host is shared with unrelated services. Builds use bounded parallelism (`jobs = 6`, `nice`), the deployment touches only its own resources, and changes to shared configuration are validated before reload.

## Phases

| # | Phase | Deliverables | Acceptance |
|---|---|---|---|
| 0 | Environment | Inspect the host, reverse proxy, tunnel and email setup; pick ports and hostname | Documented conventions; no interference with other services |
| 1 | Foundation | Rust workspace, WASM bridge and worker, React shell, pnpm and Vite, tests | Browser shows engine-rendered pixels |
| 2 | Graphics core | Tiles, document and layers, CPU compositor, blend modes, transforms, memory tracking, history, serialization | Multi-layer documents render correctly and survive undo/redo |
| 3 | Core editor | Import, navigation, layers, brush, eraser, selections, crop, masks, export, local save | Import → edit → save → reopen → export with verified pixels |
| 4 | Advanced editing | Adjustment layers, histogram, filters, advanced brushes, retouching, gradients, effects, vectors, text | Non-destructive edits on real image data |
| 5 | Professional | High bit depth, color spaces and ICC, smart objects and filters, interchange formats | Advanced state preserved through save/load |
| 6 | Backend | Axum API, migrations, sessions, Resend, account management, cloud versions, quotas, preferences | Auth flows and sync work, and never interfere with local editing |
| 7 | Security and performance | Audits, authorization and CSRF review, fuzzing, benchmarks, browser checks | Security tests pass; benchmarks documented |
| 8 | Deployment | Docker images, Compose, NGINX, TLS, migrations, smoke tests, rollback, docs | The public hostname passes browser smoke tests |

## Execution order and key decisions

1. Engine first (ADR-0001 to 0004, 0006, 0007). Every crate is native-testable before WASM.
2. WASM bindings use a JSON command protocol, with sessions for interactive operations (strokes, liquify, previews).
3. Web app: stores, worker client, viewport, tools, menus, panels, dialogs. Unit tests run in Vitest, end-to-end tests in Playwright.
4. API: configuration, errors, crypto, sessions, email, storage, routes, OpenAPI, then integration tests against PostgreSQL (ADR-0009, ADR-0010).
5. Delivery: multi-stage images, a Compose stack, the host virtual host and certificate, scripts, then public browser tests (ADR-0011).
6. Hardening: cargo-deny and audit, fuzz targets per parser, criterion benchmarks, documentation.
