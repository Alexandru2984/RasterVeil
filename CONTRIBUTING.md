# Contributing

## Ground rules

- **Classical algorithms only.** Do not use generative AI or machine-learning models in the editor. Every operation must be deterministic and explainable.
- **No fake functionality.** Every control must do what it says. Never fabricate results, previews or benchmark numbers. If something is not supported, say so in the UI.
- **Local first, private by default.** Do not upload images without an explicit user action. Do not add third-party scripts, analytics or telemetry.
- **Bounded untrusted input.** Every parser needs size and allocation limits, tests for malformed data, and a fuzz target in `fuzz/`.

## Workflow

1. Create a branch from `main`.
2. Keep commits small. Commit messages are short, imperative English ("Add OpenRaster export").
3. Before you push, run:

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
pnpm typecheck && pnpm lint && pnpm test
pnpm --filter @rasterveil/web test:e2e
```

CI runs the same checks, plus the dependency policy (`cargo deny`, `pnpm audit`) and the container builds.

## Code conventions

### Rust
- Edition 2024.
- `unsafe_code` is denied workspace-wide.
- Avoid `unwrap()` outside tests; return `EngineResult` or `AppResult`.
- Engine operations that change a document must run inside a history transaction (`doc.begin(...)` / `doc.commit()`).

### TypeScript
- `strict` mode.
- Never select new objects or arrays in Zustand selectors: select a stable slice, then derive from it.

### Engine API
- The worker protocol is JSON commands defined in `packages/wasm-bridge`. Add new commands there first, then implement them in `crates/engine-wasm`.

### API
- Every query on user data must filter by the owner. Return 404 for resources owned by other users.
- Add an integration test in `apps/api/tests/flows.rs` for every new endpoint.

### Benchmarks
- Report only numbers you measured. Record the hardware and the command in `docs/performance/benchmark-results.md`.

## Architecture decisions

For a significant decision (data representation, format, security model, infrastructure), add an ADR in `docs/adr/` with these sections: context, decision, alternatives, trade-offs and consequences.
