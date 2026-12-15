// A made-up CMYK output profile for tests. It describes no real press:
// each colored ink absorbs 90 % of one linear sRGB channel and black 92 %
// of all three. ICC v4, Lab connection space, lut16 A2B0 and B2A0 tables.

const INK = 0.9;
const BLACK = 0.92;
const WHITE = [0.95047, 1, 1.08883];
const TO_XYZ = [
  [0.4124564, 0.3575761, 0.1804375],
  [0.2126729, 0.7151522, 0.072175],
  [0.0193339, 0.119192, 0.9503041],
];
const FROM_XYZ = [
  [3.2404542, -1.5371385, -0.4985314],
  [-0.969266, 1.8760108, 0.041556],
  [0.0556434, -0.2040259, 1.0572252],
];

type V3 = [number, number, number];

const mul = (m: number[][], v: V3): V3 => [0, 1, 2].map((i) => m[i]![0]! * v[0] + m[i]![1]! * v[1] + m[i]![2]! * v[2]) as V3;
const f = (t: number) => (t > 216 / 24389 ? Math.cbrt(t) : ((24389 / 27) * t + 16) / 116);
const fInv = (t: number) => (t ** 3 > 216 / 24389 ? t ** 3 : (116 * t - 16) / (24389 / 27));

function labOfLinear(rgb: V3): V3 {
  const [x, y, z] = mul(TO_XYZ, rgb).map((v, i) => f(v / WHITE[i]!)) as V3;
  return [116 * y - 16, 500 * (x - y), 200 * (y - z)];
}

function linearOfLab([l, a, b]: V3): V3 {
  const fy = (l + 16) / 116;
  const xyz: V3 = [fInv(fy + a / 500) * WHITE[0]!, fInv(fy) * WHITE[1]!, fInv(fy - b / 200) * WHITE[2]!];
  return mul(FROM_XYZ, xyz).map((v) => Math.min(Math.max(v, 0), 1)) as V3;
}

function print(c: number, m: number, y: number, k: number): V3 {
  const s = 1 - BLACK * k;
  return [(1 - INK * c) * s, (1 - INK * m) * s, (1 - INK * y) * s];
}

function separate(lin: V3): [number, number, number, number] {
  const lo = Math.max(0, Math.min(...lin));
  const s = Math.min(Math.max(lo / (1 - INK), 1 - BLACK), 1);
  const ink = lin.map((v) => Math.min(Math.max((1 - v / s) / INK, 0), 1));
  return [ink[0]!, ink[1]!, ink[2]!, (1 - s) / BLACK];
}

class Writer {
  bytes: number[] = [];
  u8(v: number) {
    this.bytes.push(v & 0xff);
  }
  u16(v: number) {
    this.u8(v >> 8);
    this.u8(v);
  }
  u32(v: number) {
    this.u16(v >>> 16);
    this.u16(v & 0xffff);
  }
  sig(s: string) {
    for (const c of s) this.u8(c.charCodeAt(0));
  }
  s15(v: number) {
    this.u32(Math.round(v * 65536) >>> 0);
  }
  pad() {
    while (this.bytes.length % 4) this.u8(0);
  }
}

const q = (v: number) => Math.round(Math.min(Math.max(v, 0), 1) * 65535);

function mft2(inputs: number, outputs: number, grid: number, clut: number[]): number[] {
  const w = new Writer();
  w.sig("mft2");
  w.u32(0);
  w.u8(inputs);
  w.u8(outputs);
  w.u8(grid);
  w.u8(0);
  for (let i = 0; i < 9; i++) w.s15(i % 4 === 0 ? 1 : 0);
  w.u16(2);
  w.u16(2);
  for (let i = 0; i < inputs; i++) [0, 65535].forEach((v) => w.u16(v));
  clut.forEach((v) => w.u16(v));
  for (let i = 0; i < outputs; i++) [0, 65535].forEach((v) => w.u16(v));
  return w.bytes;
}

export function testCmykProfile(description = "RasterVeil test press"): Buffer {
  // v4 Lab encoding: L / 100, (a + 128) / 255, (b + 128) / 255.
  const n4 = 9;
  const a2b: number[] = [];
  for (let c = 0; c < n4; c++)
    for (let m = 0; m < n4; m++)
      for (let y = 0; y < n4; y++)
        for (let k = 0; k < n4; k++) {
          const [l, a, b] = labOfLinear(print(c / (n4 - 1), m / (n4 - 1), y / (n4 - 1), k / (n4 - 1)));
          a2b.push(q(l / 100), q((a + 128) / 255), q((b + 128) / 255));
        }
  const n3 = 17;
  const b2a: number[] = [];
  for (let l = 0; l < n3; l++)
    for (let a = 0; a < n3; a++)
      for (let b = 0; b < n3; b++) {
        const lab: V3 = [(l / (n3 - 1)) * 100, (a / (n3 - 1)) * 255 - 128, (b / (n3 - 1)) * 255 - 128];
        b2a.push(...separate(linearOfLab(lab)).map(q));
      }
  const desc = new Writer();
  desc.sig("mluc");
  desc.u32(0);
  desc.u32(1);
  desc.u32(12);
  desc.sig("enUS");
  desc.u32(description.length * 2);
  desc.u32(28);
  for (const ch of description) desc.u16(ch.charCodeAt(0));
  const wtpt = new Writer();
  wtpt.sig("XYZ ");
  wtpt.u32(0);
  [0.9642, 1, 0.8249].forEach((v) => wtpt.s15(v));
  const tags: [string, number[]][] = [
    ["desc", desc.bytes],
    ["wtpt", wtpt.bytes],
    ["A2B0", mft2(4, 3, n4, a2b)],
    ["B2A0", mft2(3, 4, n3, b2a)],
  ];
  const body = new Writer();
  const table: [string, number, number][] = [];
  let offset = 128 + 4 + tags.length * 12;
  for (const [sig, data] of tags) {
    table.push([sig, offset, data.length]);
    body.bytes.push(...data);
    body.pad();
    offset = 128 + 4 + tags.length * 12 + body.bytes.length;
  }
  const out = new Writer();
  out.u32(128 + 4 + tags.length * 12 + body.bytes.length);
  out.u32(0);
  out.u32(0x04300000);
  out.sig("prtr");
  out.sig("CMYK");
  out.sig("Lab ");
  [2026, 1, 1, 0, 0, 0].forEach((v) => out.u16(v));
  out.sig("acsp");
  for (let i = 0; i < 6; i++) out.u32(0); // platform, flags, maker, model, attributes
  out.u32(0); // intent
  [0.9642, 1, 0.8249].forEach((v) => out.s15(v));
  out.u32(0); // creator
  while (out.bytes.length < 128) out.u8(0);
  out.u32(tags.length);
  for (const [sig, off, size] of table) {
    out.sig(sig);
    out.u32(off);
    out.u32(size);
  }
  out.bytes.push(...body.bytes);
  return Buffer.from(out.bytes);
}
