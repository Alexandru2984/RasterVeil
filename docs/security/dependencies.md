# Dependency security

## Policy

- `cargo deny check` (configuration in `deny.toml`) checks four things:
  - **advisories:** the RustSec database;
  - **licenses:** an allow-list of permissive licenses;
  - **bans:** wildcard version requirements are denied, and duplicate versions are reported;
  - **sources:** crates.io only, with no git dependencies.
- `pnpm audit` checks the npm dependency tree.
- Both run in CI (`.github/workflows/ci.yml`).
- Versions are pinned through `Cargo.lock` and `pnpm-lock.yaml`. pnpm's `minimumReleaseAge` delays brand-new releases (supply-chain hygiene); `pnpm-workspace.yaml` lists the explicit exceptions.

## Current status (2026-12-08)

| Check | Result |
|---|---|
| `cargo audit` (RustSec, 1627 advisories, 399 crates) | **No vulnerabilities.** 2 "unmaintained" warnings, below |
| `cargo deny check` | Passes; duplicate versions reported as warnings only |
| `pnpm audit` | No known vulnerabilities |

### Accepted advisories

| ID | Crate | Kind | Assessment |
|---|---|---|---|
| RUSTSEC-2026-0206 | rustybuzz 0.20.1 | unmaintained | Text shaping for text layers. No known vulnerability. It runs inside the WASM sandbox on fonts the user chooses. Plan: migrate to a maintained shaper when its WASM size and API are acceptable |
| RUSTSEC-2026-0192 | ttf-parser 0.25.1 | unmaintained | Font parsing for user-loaded fonts. No known vulnerability. Fuzzed by the `font_register` target, with input capped at 64 MiB per font. Same migration plan |

Both are recorded with their reasons in `deny.toml`, so new advisories still fail CI.

## Runtime exposure

- The API's attack surface comes mainly from axum, hyper, tower, sqlx, argon2, totp-rs, aes-gcm and reqwest (rustls) dependencies.
- Uploaded projects are parsed only by the engine's own `.rvl` reader (memory-safe Rust, fuzzed).
- The API never decodes images.
