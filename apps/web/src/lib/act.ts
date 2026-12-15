// Color table files (.act): 256 RGB triples, optionally followed by the
// number of colors and the transparent index (big-endian 16-bit each).

export type Rgb8 = [number, number, number];

/** Reads a color table. A transparent entry inside the table is dropped:
 *  Indexed Color images keep transparency as an extra index. */
export function parseAct(bytes: Uint8Array): Rgb8[] {
  if (bytes.length !== 768 && bytes.length !== 772) throw new Error("A color table file has 768 or 772 bytes.");
  let count = 256;
  let transparent = -1;
  if (bytes.length === 772) {
    const n = (bytes[768]! << 8) | bytes[769]!;
    if (n >= 1 && n <= 256) count = n;
    const t = (bytes[770]! << 8) | bytes[771]!;
    if (t < count) transparent = t;
  }
  const out: Rgb8[] = [];
  for (let i = 0; i < count; i++) {
    if (i !== transparent) out.push([bytes[i * 3]!, bytes[i * 3 + 1]!, bytes[i * 3 + 2]!]);
  }
  if (out.length === 0) throw new Error("The color table is empty.");
  return out;
}

/** Writes a color table with its count; `transparency` marks the index
 *  after the colors as transparent when there is room for it. */
export function serializeAct(palette: readonly Rgb8[], transparency: boolean): Uint8Array {
  if (palette.length < 1 || palette.length > 256) throw new Error("A color table has 1–256 colors.");
  const out = new Uint8Array(772);
  palette.forEach((c, i) => out.set(c, i * 3));
  out[768] = palette.length >> 8;
  out[769] = palette.length & 0xff;
  const t = transparency && palette.length < 256 ? palette.length : 0xffff;
  out[770] = t >> 8;
  out[771] = t & 0xff;
  return out;
}

/** `n` evenly spaced grays. */
export function grayTable(n: number): Rgb8[] {
  return Array.from({ length: n }, (_, i) => {
    const v = Math.round((i * 255) / Math.max(1, n - 1));
    return [v, v, v];
  });
}

/** The 216-color web palette. */
export function webTable(): Rgb8[] {
  const out: Rgb8[] = [];
  for (let r = 0; r < 6; r++) for (let g = 0; g < 6; g++) for (let b = 0; b < 6; b++) out.push([r * 51, g * 51, b * 51]);
  return out;
}
