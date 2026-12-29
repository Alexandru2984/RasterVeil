# Third-party notices

RasterVeil is available under the [MIT license](LICENSE). It includes or links the open-source components listed below, each under its own license. The full license texts ship with the respective packages. For the bundled fonts, they are served at `/licenses/`.

## Bundled fonts (served with the web app)

| Font | License | Source |
|---|---|---|
| Roboto (Regular, Italic, Bold, Bold Italic) | Apache License 2.0 | Google Fonts / googlefonts/roboto |
| Lato (Regular, Italic, Bold, Bold Italic) | SIL Open Font License 1.1 | Łukasz Dziedzic / Google Fonts |

The license texts are in `apps/web/public/licenses/`.

## Web app runtime dependencies (npm)

| Package | License |
|---|---|
| react, react-dom | MIT |
| @radix-ui/react-* (context-menu, dialog, dropdown-menu, menubar, popover, select, slider, tabs, tooltip) | MIT |
| zustand | MIT |
| idb | ISC |
| lucide-react | ISC |

Development-only tools are not distributed: Vite, TypeScript, Tailwind CSS, ESLint, Vitest, Playwright, Testing Library, fake-indexeddb.

## Rust crates

The engine (compiled to WebAssembly) and the API link roughly 450 crates from crates.io. Every crate is permissively licensed, and `cargo deny check licenses` enforces the allow-list in `deny.toml`. Most crates are dual-licensed MIT / Apache-2.0.

Notable components:

| Area | Crates | License |
|---|---|---|
| Image codecs | image, png, zune-jpeg, image-webp, gif, tiff, exr, fdeflate, miniz_oxide, weezl | MIT / Apache-2.0 / Zlib / BSD-3-Clause |
| Color management | moxcms, pxfm | BSD-3-Clause / Apache-2.0 |
| Text | rustybuzz, ttf-parser | MIT / Apache-2.0 |
| Vector rasterization | tiny-skia | BSD-3-Clause |
| FFT | rustfft | MIT / Apache-2.0 |
| Compression | lz4_flex | MIT |
| WebAssembly bindings | wasm-bindgen, js-sys, web-sys, wasm-bindgen-futures | MIT / Apache-2.0 |
| Parallelism (worker threads in the browser) | rayon, rayon-core, crossbeam, wasm-bindgen-rayon | MIT / Apache-2.0 / Apache-2.0 |
| GPU (WebGPU, Vulkan for tests) | wgpu, wgpu-core, wgpu-hal, wgpu-types, naga, ash, gpu-allocator, bytemuck | MIT / Apache-2.0 |
| HTTP server | axum, hyper, tokio, tower, tower-http | MIT |
| Sessions and auth | tower-sessions, axum-login, argon2, totp-rs, aes-gcm, sha2, hmac | MIT / Apache-2.0 |
| Database | sqlx | MIT / Apache-2.0 |
| TLS for outgoing email | rustls, aws-lc-rs, webpki | Apache-2.0 / ISC / OpenSSL-derived ISC |
| OpenAPI | utoipa | MIT / Apache-2.0 |
| QR codes | qrcode | MIT / Apache-2.0 |
| Unicode data | icu_* | Unicode-3.0 |

To regenerate a full per-crate list:

```sh
cargo deny list --layout license
```

## Container base images

| Image | Contents and license |
|---|---|
| `gcr.io/distroless/cc-debian13` | Debian packages under their respective licenses |
| `nginx:alpine` | NGINX (BSD-2-Clause) and Alpine packages |
| `postgres:alpine` | PostgreSQL (PostgreSQL License) |
