// Writes .br and .gz copies next to every .wasm file, so that NGINX does not compress the engine
// again for each visitor. Each copy is decompressed and compared with the original.
import { readdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { promisify } from "node:util";
import { brotliCompress, brotliDecompressSync, constants, gunzipSync, gzip } from "node:zlib";

const directory = process.argv[2];
const files = readdirSync(directory, { recursive: true }).filter((name) => name.endsWith(".wasm"));
if (files.length === 0) throw new Error(`no .wasm files in ${directory}`);

await Promise.all(
  files.map(async (name) => {
    const path = join(directory, name);
    const original = readFileSync(path);
    const [br, gz] = await Promise.all([
      promisify(brotliCompress)(original, {
        params: {
          [constants.BROTLI_PARAM_QUALITY]: 11,
          [constants.BROTLI_PARAM_LGWIN]: 24,
          [constants.BROTLI_PARAM_SIZE_HINT]: original.length,
        },
      }),
      promisify(gzip)(original, { level: 9 }),
    ]);
    if (!brotliDecompressSync(br).equals(original) || !gunzipSync(gz).equals(original)) {
      throw new Error(`a compressed copy of ${name} differs from the original`);
    }
    writeFileSync(`${path}.br`, br);
    writeFileSync(`${path}.gz`, gz);
    console.log(`${name}: ${original.length} bytes, br ${br.length}, gz ${gz.length}`);
  }),
);
