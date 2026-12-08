// Startup capability check. The engine is compiled with WebAssembly SIMD128
// and bulk-memory; without them it would fail with an opaque compile error,
// so missing features are reported up front with a clear message.

// Minimal modules that use one feature each (validated, never instantiated).
const SIMD = new Uint8Array([0, 97, 115, 109, 1, 0, 0, 0, 1, 5, 1, 96, 0, 1, 123, 3, 2, 1, 0, 10, 10, 1, 8, 0, 65, 0, 253, 15, 253, 98, 11]);
const BULK_MEMORY = new Uint8Array([0, 97, 115, 109, 1, 0, 0, 0, 1, 4, 1, 96, 0, 0, 3, 2, 1, 0, 5, 3, 1, 0, 1, 10, 14, 1, 12, 0, 65, 0, 65, 0, 65, 0, 252, 10, 0, 0, 11]);

export function missingFeatures(env: { WebAssembly?: typeof WebAssembly; Worker?: unknown; indexedDB?: unknown } = globalThis): string[] {
  const missing: string[] = [];
  const wasm = env.WebAssembly;
  if (!wasm || typeof wasm.validate !== "function") missing.push("WebAssembly");
  else {
    if (!wasm.validate(SIMD)) missing.push("WebAssembly SIMD");
    if (!wasm.validate(BULK_MEMORY)) missing.push("WebAssembly bulk memory");
  }
  if (typeof env.Worker !== "function") missing.push("Web Workers");
  if (!env.indexedDB) missing.push("IndexedDB");
  return missing;
}

export function unsupportedMessage(missing: readonly string[]): string {
  return `This browser lacks ${missing.join(", ")}, which the image engine needs. Use a current version of Chrome, Edge, Firefox or Safari (16.4 or later).`;
}
