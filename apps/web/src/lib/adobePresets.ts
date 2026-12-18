// Parsers for Photoshop preset files:
//   .ase — Adobe Swatch Exchange (read & write)
//   .grd — Photoshop Gradients (version 5 descriptor & version 3 legacy)
//   .pat — Photoshop Patterns (version 1 8BPT, raw & PackBits RLE)
//   .asl — Photoshop Layer Styles (version 2 8BSL descriptors)
//
// All readers enforce strict byte, recursion and dimension bounds against
// malformed or truncated files.

import type { BlendMode, Gradient, LayerEffect } from "@rasterveil/wasm-bridge";

export type Rgb = [number, number, number];

const MAX_FILE_BYTES = 32 * 1024 * 1024;
const MAX_ITEMS = 4096;
const MAX_DEPTH = 16;
const MAX_PAT_DIM = 2048;
const MAX_PAT_PIXELS = 4_000_000;

export interface ParsedSwatch {
  name: string;
  color: Rgb;
  group?: string;
}

export interface ParsedGradient {
  name: string;
  gradient: Gradient;
}

export interface ParsedPattern {
  name: string;
  width: number;
  height: number;
  rgba: Uint8Array<ArrayBuffer>;
}

export interface ParsedStyle {
  name: string;
  effects: LayerEffect[];
}

class Reader {
  readonly view: DataView;
  readonly bytes: Uint8Array;
  pos = 0;

  constructor(buf: Uint8Array) {
    if (buf.byteLength > MAX_FILE_BYTES) throw new Error("Preset file exceeds 32 MB limit.");
    this.bytes = buf;
    this.view = new DataView(buf.buffer, buf.byteOffset, buf.byteLength);
  }

  get remaining(): number {
    return this.bytes.byteLength - this.pos;
  }

  need(n: number): void {
    if (n < 0 || this.pos + n > this.bytes.byteLength) throw new Error("Unexpected end of preset file.");
  }

  u8(): number {
    this.need(1);
    return this.bytes[this.pos++]!;
  }

  u16(): number {
    this.need(2);
    const v = this.view.getUint16(this.pos, false);
    this.pos += 2;
    return v;
  }

  i16(): number {
    this.need(2);
    const v = this.view.getInt16(this.pos, false);
    this.pos += 2;
    return v;
  }

  u32(): number {
    this.need(4);
    const v = this.view.getUint32(this.pos, false);
    this.pos += 4;
    return v;
  }

  i32(): number {
    this.need(4);
    const v = this.view.getInt32(this.pos, false);
    this.pos += 4;
    return v;
  }

  f32(): number {
    this.need(4);
    const v = this.view.getFloat32(this.pos, false);
    this.pos += 4;
    return v;
  }

  f64(): number {
    this.need(8);
    const v = this.view.getFloat64(this.pos, false);
    this.pos += 8;
    return v;
  }

  ascii(n: number): string {
    this.need(n);
    let s = "";
    for (let i = 0; i < n; i++) s += String.fromCharCode(this.bytes[this.pos + i]!);
    this.pos += n;
    return s;
  }

  slice(n: number): Uint8Array {
    this.need(n);
    const out = this.bytes.subarray(this.pos, this.pos + n);
    this.pos += n;
    return out;
  }

  skip(n: number): void {
    this.need(n);
    this.pos += n;
  }

  utf16(chars: number): string {
    if (chars > 65536) throw new Error("String in preset file is too long.");
    this.need(chars * 2);
    let out = "";
    for (let i = 0; i < chars; i++) {
      const code = this.view.getUint16(this.pos, false);
      this.pos += 2;
      if (code !== 0) out += String.fromCharCode(code);
    }
    return out;
  }

  unicodeString(): string {
    return this.utf16(this.u32());
  }

  pascalString(): string {
    const len = this.u8();
    return this.ascii(len);
  }

  key(): string {
    const len = this.u32();
    return this.ascii(len === 0 ? 4 : Math.min(len, 256));
  }
}

const clamp01 = (v: number) => (Number.isFinite(v) ? Math.max(0, Math.min(1, v)) : 0);

/** Converts CIE L*a*b* (L in 0–100, a/b in -128..127, D50/D65 approximate) to sRGB 0–1. */
function labToRgb(L: number, a: number, b: number): Rgb {
  const fy = (L + 16) / 116;
  const fx = a / 500 + fy;
  const fz = fy - b / 200;
  const f = (t: number) => (t > 0.206893 ? t * t * t : (t - 16 / 116) / 7.787);
  const X = f(fx) * 0.95047;
  const Y = f(fy);
  const Z = f(fz) * 1.08883;
  const rl = 3.2406 * X - 1.5372 * Y - 0.4986 * Z;
  const gl = -0.9689 * X + 1.8758 * Y + 0.0415 * Z;
  const bl = 0.0557 * X - 0.204 * Y + 1.057 * Z;
  const enc = (c: number) => {
    const v = clamp01(c);
    return v <= 0.0031308 ? 12.92 * v : 1.055 * v ** (1 / 2.4) - 0.055;
  };
  return [enc(rl), enc(gl), enc(bl)];
}

function hsbToRgb(hDeg: number, sPct: number, bPct: number): Rgb {
  const h = ((hDeg % 360) + 360) % 360;
  const s = clamp01(sPct / 100);
  const v = clamp01(bPct / 100);
  const c = v * s;
  const x = c * (1 - Math.abs(((h / 60) % 2) - 1));
  const m = v - c;
  const [r, g, b] =
    h < 60 ? [c, x, 0] : h < 120 ? [x, c, 0] : h < 180 ? [0, c, x] : h < 240 ? [0, x, c] : h < 300 ? [x, 0, c] : [c, 0, x];
  return [clamp01(r + m), clamp01(g + m), clamp01(b + m)];
}

function cmykToRgb(c: number, m: number, y: number, k: number): Rgb {
  const kk = 1 - clamp01(k);
  return [clamp01((1 - clamp01(c)) * kk), clamp01((1 - clamp01(m)) * kk), clamp01((1 - clamp01(y)) * kk)];
}

// ------------------------------------------------------------------ ASE

/** Reads an Adobe Swatch Exchange (`.ase`) file. */
export function parseAse(bytes: Uint8Array): ParsedSwatch[] {
  const r = new Reader(bytes);
  if (r.remaining < 12 || r.ascii(4) !== "ASEF") throw new Error("Not an Adobe Swatch Exchange (.ase) file.");
  const major = r.u16();
  r.u16(); // minor
  if (major !== 1) throw new Error(`Unsupported ASE version ${major}.`);
  const blocks = Math.min(r.u32(), MAX_ITEMS * 2);
  const out: ParsedSwatch[] = [];
  let group: string | undefined;

  for (let i = 0; i < blocks && r.remaining >= 6; i++) {
    const type = r.u16();
    const len = r.u32();
    const end = r.pos + len;
    if (end > bytes.byteLength) throw new Error("Truncated ASE block.");

    if (type === 0xc001) {
      const chars = r.u16();
      group = r.utf16(chars).trim() || undefined;
    } else if (type === 0xc002) {
      group = undefined;
    } else if (type === 0x0001 && out.length < MAX_ITEMS) {
      const chars = r.u16();
      const name = r.utf16(chars).trim() || `Swatch ${out.length + 1}`;
      const model = r.ascii(4);
      let color: Rgb | null = null;
      if (model === "RGB ") {
        color = [clamp01(r.f32()), clamp01(r.f32()), clamp01(r.f32())];
      } else if (model === "CMYK") {
        color = cmykToRgb(r.f32(), r.f32(), r.f32(), r.f32());
      } else if (model === "GRAY") {
        const g = clamp01(r.f32());
        color = [g, g, g];
      } else if (model === "LAB ") {
        const l = r.f32();
        color = labToRgb(l <= 1.0 ? l * 100 : l, r.f32(), r.f32());
      }
      if (color) out.push({ name, color, group });
    }
    r.pos = end;
  }
  if (out.length === 0) throw new Error("No swatches found in this ASE file.");
  return out;
}

/** Writes RGB swatches to an Adobe Swatch Exchange (`.ase`) binary buffer. */
export function serializeAse(swatches: readonly ParsedSwatch[]): Uint8Array<ArrayBuffer> {
  const chunks: Uint8Array[] = [];
  let total = 12;
  for (const sw of swatches) {
    const name = sw.name.slice(0, 128);
    const chars = name.length + 1;
    // block body: u16 chars + utf16 + 4 model + 12 floats + u16 color type
    const bodyLen = 2 + chars * 2 + 4 + 12 + 2;
    const block = new Uint8Array(6 + bodyLen);
    const dv = new DataView(block.buffer);
    let p = 0;
    dv.setUint16(p, 0x0001, false);
    p += 2;
    dv.setUint32(p, bodyLen, false);
    p += 4;
    dv.setUint16(p, chars, false);
    p += 2;
    for (let i = 0; i < name.length; i++) {
      dv.setUint16(p, name.charCodeAt(i), false);
      p += 2;
    }
    dv.setUint16(p, 0, false);
    p += 2;
    block[p++] = 0x52; // R
    block[p++] = 0x47; // G
    block[p++] = 0x42; // B
    block[p++] = 0x20; // ' '
    dv.setFloat32(p, clamp01(sw.color[0]), false);
    p += 4;
    dv.setFloat32(p, clamp01(sw.color[1]), false);
    p += 4;
    dv.setFloat32(p, clamp01(sw.color[2]), false);
    p += 4;
    dv.setUint16(p, 2, false); // normal color
    chunks.push(block);
    total += block.byteLength;
  }
  const out = new Uint8Array(new ArrayBuffer(total));
  const dv = new DataView(out.buffer);
  out.set([0x41, 0x53, 0x45, 0x46], 0); // ASEF
  dv.setUint16(4, 1, false);
  dv.setUint16(6, 0, false);
  dv.setUint32(8, chunks.length, false);
  let off = 12;
  for (const c of chunks) {
    out.set(c, off);
    off += c.byteLength;
  }
  return out;
}

// ------------------------------------------------------------------ Photoshop Descriptors (shared by GRD & ASL)

type DescValue =
  | { kind: "objc"; classId: string; fields: Record<string, DescValue> }
  | { kind: "list"; items: DescValue[] }
  | { kind: "double"; value: number }
  | { kind: "unit"; unit: string; value: number }
  | { kind: "string"; value: string }
  | { kind: "enum"; type: string; value: string }
  | { kind: "long"; value: number }
  | { kind: "bool"; value: boolean }
  | { kind: "other" };

function readDescValue(r: Reader, depth: number): DescValue {
  if (depth > MAX_DEPTH) throw new Error("Preset descriptor nesting limit exceeded.");
  const tag = r.ascii(4);
  switch (tag) {
    case "Objc":
    case "GlbO":
      return readDescriptor(r, depth + 1);
    case "VlLs": {
      const count = Math.min(r.u32(), MAX_ITEMS);
      const items: DescValue[] = [];
      for (let i = 0; i < count; i++) items.push(readDescValue(r, depth + 1));
      return { kind: "list", items };
    }
    case "doub":
      return { kind: "double", value: r.f64() };
    case "UntF": {
      const unit = r.ascii(4);
      const value = r.f64();
      return { kind: "unit", unit, value };
    }
    case "TEXT":
      return { kind: "string", value: r.unicodeString() };
    case "enum": {
      const type = r.key();
      const value = r.key();
      return { kind: "enum", type, value };
    }
    case "long":
      return { kind: "long", value: r.i32() };
    case "comp":
      r.skip(8);
      return { kind: "other" };
    case "bool":
      return { kind: "bool", value: r.u8() !== 0 };
    case "type":
    case "GlbC":
      r.unicodeString();
      r.key();
      return { kind: "other" };
    case "alis":
    case "tdta":
    case "ObAr":
    case "Pth ": {
      const len = r.u32();
      r.skip(len);
      return { kind: "other" };
    }
    case "obj ": {
      const n = Math.min(r.u32(), MAX_ITEMS);
      for (let i = 0; i < n; i++) {
        const ref = r.ascii(4);
        if (ref === "prop") {
          r.unicodeString();
          r.key();
          r.key();
        } else if (ref === "Clss") {
          r.unicodeString();
          r.key();
        } else if (ref === "Enmr") {
          r.unicodeString();
          r.key();
          r.key();
          r.key();
        } else if (ref === "rele" || ref === "Idnt" || ref === "indx") {
          r.u32();
        } else if (ref === "name") {
          r.unicodeString();
        } else {
          throw new Error(`Unsupported descriptor reference type ${ref}.`);
        }
      }
      return { kind: "other" };
    }
    default:
      throw new Error(`Unsupported Photoshop descriptor tag “${tag}”.`);
  }
}

function readDescriptor(r: Reader, depth = 0): Extract<DescValue, { kind: "objc" }> {
  if (depth > MAX_DEPTH) throw new Error("Preset descriptor nesting limit exceeded.");
  r.unicodeString(); // class display name
  const classId = r.key();
  const count = Math.min(r.u32(), MAX_ITEMS);
  const fields: Record<string, DescValue> = {};
  for (let i = 0; i < count; i++) {
    const key = r.key();
    fields[key] = readDescValue(r, depth + 1);
  }
  return { kind: "objc", classId, fields };
}

function asObjc(v: DescValue | undefined): Extract<DescValue, { kind: "objc" }> | null {
  return v && v.kind === "objc" ? v : null;
}
function asList(v: DescValue | undefined): DescValue[] {
  return v && v.kind === "list" ? v.items : [];
}
function asNum(v: DescValue | undefined, fallback = 0): number {
  if (!v) return fallback;
  if (v.kind === "double" || v.kind === "unit" || v.kind === "long") return Number.isFinite(v.value) ? v.value : fallback;
  return fallback;
}
function asBool(v: DescValue | undefined, fallback = false): boolean {
  return v && v.kind === "bool" ? v.value : fallback;
}
function asStr(v: DescValue | undefined, fallback = ""): string {
  return v && v.kind === "string" ? v.value : fallback;
}
function asEnum(v: DescValue | undefined): string {
  return v && v.kind === "enum" ? v.value : "";
}

function descColor(v: DescValue | undefined): Rgb {
  const o = asObjc(v);
  if (!o) return [0, 0, 0];
  const f = o.fields;
  if (o.classId === "RGBC" || "Rd  " in f) {
    return [clamp01(asNum(f["Rd  "]) / 255), clamp01(asNum(f["Grn "]) / 255), clamp01(asNum(f["Bl  "]) / 255)];
  }
  if (o.classId === "Grsc" || "Gry " in f) {
    // Photoshop stores Grayscale as black ink % (0 = white, 100 = black).
    const g = clamp01(1 - asNum(f["Gry "]) / 100);
    return [g, g, g];
  }
  if (o.classId === "HSBC" || "H   " in f) {
    return hsbToRgb(asNum(f["H   "]), asNum(f["Strt"]), asNum(f["Brgh"]));
  }
  if (o.classId === "CMYC" || "Cyn " in f) {
    return cmykToRgb(asNum(f["Cyn "]) / 100, asNum(f["Mgnt"]) / 100, asNum(f["Ylw "]) / 100, asNum(f["Blck"]) / 100);
  }
  if (o.classId === "LbCl" || "Lmnc" in f) {
    return labToRgb(asNum(f["Lmnc"]), asNum(f["A   "]), asNum(f["B   "]));
  }
  return [0, 0, 0];
}

function gradientFromDescriptor(o: Extract<DescValue, { kind: "objc" }>): ParsedGradient | null {
  const f = o.fields;
  const form = asEnum(f["GrdF"]);
  if (form && form !== "CstS") return null; // Noise gradients are not supported.
  const name = asStr(f["Nm  "], "Gradient").trim() || "Gradient";
  const colorStops = asList(f["Clrs"])
    .map((item) => {
      const st = asObjc(item);
      if (!st) return null;
      const pos = clamp01(asNum(st.fields["Lctn"]) / 4096);
      const type = asEnum(st.fields["Type"]);
      const color: Rgb = type === "FrgC" ? [0, 0, 0] : type === "BckC" ? [1, 1, 1] : descColor(st.fields["Clr "]);
      return { pos, color };
    })
    .filter((s): s is { pos: number; color: Rgb } => s !== null)
    .sort((a, b) => a.pos - b.pos);

  const opacityStops = asList(f["Trns"])
    .map((item) => {
      const st = asObjc(item);
      if (!st) return null;
      return {
        pos: clamp01(asNum(st.fields["Lctn"]) / 4096),
        opacity: clamp01(asNum(st.fields["Opct"], 100) / 100),
      };
    })
    .filter((s): s is { pos: number; opacity: number } => s !== null)
    .sort((a, b) => a.pos - b.pos);

  if (colorStops.length === 0) return null;
  if (colorStops.length === 1) colorStops.push({ pos: 1, color: colorStops[0]!.color });
  if (opacityStops.length === 0) opacityStops.push({ pos: 0, opacity: 1 }, { pos: 1, opacity: 1 });
  return { name, gradient: { color_stops: colorStops, opacity_stops: opacityStops } };
}

// ------------------------------------------------------------------ GRD

/** Reads a Photoshop Gradient (`.grd`, version 5 or 3) file. */
export function parseGrd(bytes: Uint8Array): ParsedGradient[] {
  const r = new Reader(bytes);
  if (r.remaining < 6 || r.ascii(4) !== "8BGR") throw new Error("Not a Photoshop Gradient (.grd) file.");
  const version = r.u16();
  const out: ParsedGradient[] = [];

  if (version === 5) {
    const descVer = r.u32();
    if (descVer !== 16) throw new Error(`Unsupported GRD descriptor version ${descVer}.`);
    const root = readDescriptor(r);
    for (const item of asList(root.fields["GrdL"])) {
      const outer = asObjc(item);
      if (!outer) continue;
      const inner = asObjc(outer.fields["Grad"]) ?? outer;
      const g = gradientFromDescriptor(inner);
      if (g) out.push(g);
    }
  } else if (version === 3) {
    const count = Math.min(r.u16(), MAX_ITEMS);
    for (let i = 0; i < count; i++) {
      const name = r.pascalString().trim() || `Gradient ${i + 1}`;
      const nColors = Math.min(r.u16(), 256);
      const colorStops: { pos: number; color: Rgb }[] = [];
      for (let c = 0; c < nColors; c++) {
        const loc = r.u32();
        r.u32(); // midpoint
        const space = r.u16();
        const c0 = r.u16();
        const c1 = r.u16();
        const c2 = r.u16();
        const c3 = r.u16();
        r.u16(); // stop type
        const color: Rgb =
          space === 0
            ? [c0 / 65535, c1 / 65535, c2 / 65535]
            : space === 1
              ? hsbToRgb((c0 / 65535) * 360, (c1 / 65535) * 100, (c2 / 65535) * 100)
              : space === 2
                ? cmykToRgb(1 - c0 / 65535, 1 - c1 / 65535, 1 - c2 / 65535, 1 - c3 / 65535)
                : [c0 / 65535, c0 / 65535, c0 / 65535];
        colorStops.push({ pos: clamp01(loc / 4096), color });
      }
      const nOpac = Math.min(r.u16(), 256);
      const opacityStops: { pos: number; opacity: number }[] = [];
      for (let t = 0; t < nOpac; t++) {
        const loc = r.u32();
        r.u32(); // midpoint
        const op = r.u16();
        opacityStops.push({ pos: clamp01(loc / 4096), opacity: clamp01(op / 255) });
      }
      r.skip(2); // expansion count
      if (colorStops.length > 0) {
        if (colorStops.length === 1) colorStops.push({ pos: 1, color: colorStops[0]!.color });
        if (opacityStops.length === 0) opacityStops.push({ pos: 0, opacity: 1 }, { pos: 1, opacity: 1 });
        out.push({
          name,
          gradient: {
            color_stops: colorStops.sort((a, b) => a.pos - b.pos),
            opacity_stops: opacityStops.sort((a, b) => a.pos - b.pos),
          },
        });
      }
    }
  } else {
    throw new Error(`Unsupported GRD version ${version}.`);
  }

  if (out.length === 0) throw new Error("No supported gradients found in this GRD file.");
  return out;
}

// ------------------------------------------------------------------ PAT

function decodePackBits(r: Reader, width: number, height: number, bytesPerSample: number): Uint8Array {
  const rowBytes = width * bytesPerSample;
  const rowLens: number[] = [];
  for (let y = 0; y < height; y++) rowLens.push(r.u16());
  const out = new Uint8Array(rowBytes * height);
  for (let y = 0; y < height; y++) {
    const src = r.slice(rowLens[y]!);
    let si = 0;
    let di = y * rowBytes;
    const rowEnd = di + rowBytes;
    while (si < src.length && di < rowEnd) {
      const n = (src[si++]! << 24) >> 24; // signed i8
      if (n >= 0) {
        const count = Math.min(n + 1, src.length - si, rowEnd - di);
        out.set(src.subarray(si, si + count), di);
        si += n + 1;
        di += count;
      } else if (n !== -128) {
        const count = Math.min(1 - n, rowEnd - di);
        const val = src[si++] ?? 0;
        out.fill(val, di, di + count);
        di += count;
      }
    }
  }
  return out;
}

/** Reads a Photoshop Pattern (`.pat`) file into straight-alpha RGBA8 tiles. */
export function parsePat(bytes: Uint8Array): ParsedPattern[] {
  const r = new Reader(bytes);
  if (r.remaining < 10 || r.ascii(4) !== "8BPT") throw new Error("Not a Photoshop Pattern (.pat) file.");
  const ver = r.u16();
  if (ver !== 1) throw new Error(`Unsupported PAT version ${ver}.`);
  const count = Math.min(r.u32(), 256);
  const out: ParsedPattern[] = [];

  for (let i = 0; i < count && r.remaining >= 16; i++) {
    const pVer = r.u32();
    if (pVer !== 1) throw new Error(`Unsupported pattern record version ${pVer}.`);
    const mode = r.u32(); // 1=Gray, 2=Indexed, 3=RGB, 4=CMYK
    const height = r.u16();
    const width = r.u16();
    if (width === 0 || height === 0 || width > MAX_PAT_DIM || height > MAX_PAT_DIM || width * height > MAX_PAT_PIXELS) {
      throw new Error(`Pattern #${i + 1} has unsupported dimensions (${width} × ${height}).`);
    }
    const name = r.unicodeString().trim() || `Pattern ${i + 1}`;
    r.pascalString(); // pattern UUID string

    let palette: Uint8Array | null = null;
    if (mode === 2) {
      palette = r.slice(768);
      r.skip(4);
    }

    // Virtual Memory Array List (VMAL)
    const vmVer = r.u32();
    if (vmVer !== 3) throw new Error(`Unsupported pattern VMAL version ${vmVer}.`);
    const vmLen = r.u32();
    const vmEnd = r.pos + vmLen;
    if (vmEnd > bytes.byteLength) throw new Error("Truncated pattern pixel data.");
    r.skip(16); // top, left, bottom, right
    const numCh = Math.min(r.u32(), 64);

    const channels: Uint8Array[] = [];
    for (let c = 0; c < numCh && r.pos + 4 <= vmEnd; c++) {
      const written = r.u32();
      if (written === 0) continue;
      if (r.pos + 4 > vmEnd) break;
      const chLen = r.u32();
      const chEnd = r.pos + chLen;
      if (chEnd > vmEnd) throw new Error("Truncated pattern channel.");
      if (chLen < 23) {
        r.pos = chEnd;
        continue;
      }
      const depth = r.u32();
      const top = r.i32();
      const left = r.i32();
      const bottom = r.i32();
      const right = r.i32();
      r.u16(); // depth repeated
      const comp = r.u8();
      const cw = Math.max(0, right - left);
      const ch = Math.max(0, bottom - top);
      const bps = depth === 16 ? 2 : 1;
      if (cw === width && ch === height && (depth === 8 || depth === 16)) {
        const raw = comp === 1 ? decodePackBits(r, cw, ch, bps) : r.slice(cw * ch * bps);
        if (bps === 1) {
          channels.push(raw);
        } else {
          const down = new Uint8Array(cw * ch);
          for (let p = 0; p < down.length; p++) down[p] = raw[p * 2]!;
          channels.push(down);
        }
      }
      r.pos = chEnd;
    }
    r.pos = vmEnd;

    const rgba = new Uint8Array(new ArrayBuffer(width * height * 4));
    const n = width * height;
    if (mode === 3 && channels.length >= 3) {
      const [cr, cg, cb, ca] = channels;
      for (let p = 0; p < n; p++) {
        rgba[p * 4] = cr![p]!;
        rgba[p * 4 + 1] = cg![p]!;
        rgba[p * 4 + 2] = cb![p]!;
        rgba[p * 4 + 3] = ca ? ca[p]! : 255;
      }
    } else if (mode === 1 && channels.length >= 1) {
      const [cg, ca] = channels;
      for (let p = 0; p < n; p++) {
        const v = cg![p]!;
        rgba[p * 4] = v;
        rgba[p * 4 + 1] = v;
        rgba[p * 4 + 2] = v;
        rgba[p * 4 + 3] = ca ? ca[p]! : 255;
      }
    } else if (mode === 2 && palette && channels.length >= 1) {
      const idx = channels[0]!;
      const ca = channels[1];
      for (let p = 0; p < n; p++) {
        const k = idx[p]! * 3;
        rgba[p * 4] = palette[k]!;
        rgba[p * 4 + 1] = palette[k + 1]!;
        rgba[p * 4 + 2] = palette[k + 2]!;
        rgba[p * 4 + 3] = ca ? ca[p]! : 255;
      }
    } else if (mode === 4 && channels.length >= 4) {
      const [cc, cm, cy, ck, ca] = channels;
      for (let p = 0; p < n; p++) {
        const rgb = cmykToRgb(1 - cc![p]! / 255, 1 - cm![p]! / 255, 1 - cy![p]! / 255, 1 - ck![p]! / 255);
        rgba[p * 4] = Math.round(rgb[0] * 255);
        rgba[p * 4 + 1] = Math.round(rgb[1] * 255);
        rgba[p * 4 + 2] = Math.round(rgb[2] * 255);
        rgba[p * 4 + 3] = ca ? ca[p]! : 255;
      }
    } else {
      continue;
    }
    out.push({ name, width, height, rgba });
  }

  if (out.length === 0) throw new Error("No supported patterns found in this PAT file.");
  return out;
}

// ------------------------------------------------------------------ ASL

const BLEND_MAP: Record<string, BlendMode> = {
  Nrml: "normal",
  Dslv: "dissolve",
  Drkn: "darken",
  Mltp: "multiply",
  CBrn: "color-burn",
  linearBurn: "linear-burn",
  darkerColor: "darker-color",
  Lghn: "lighten",
  Scrn: "screen",
  CDdg: "color-dodge",
  linearDodge: "linear-dodge",
  lighterColor: "lighter-color",
  Ovrl: "overlay",
  SftL: "soft-light",
  HrdL: "hard-light",
  vividLight: "vivid-light",
  linearLight: "linear-light",
  pinLight: "pin-light",
  hardMix: "hard-mix",
  Dfrn: "difference",
  Xclu: "exclusion",
  blendSubtraction: "subtract",
  blendDivide: "divide",
  "H   ": "hue",
  Strt: "saturation",
  "Clr ": "color",
  Lmns: "luminosity",
};

function blendOf(v: DescValue | undefined, fallback: BlendMode = "normal"): BlendMode {
  return BLEND_MAP[asEnum(v)] ?? fallback;
}

function effectsFromDescriptor(lefx: Extract<DescValue, { kind: "objc" }>): LayerEffect[] {
  const f = lefx.fields;
  const out: LayerEffect[] = [];

  const drsh = asObjc(f["DrSh"]);
  if (drsh) {
    out.push({
      type: "drop-shadow",
      enabled: asBool(drsh.fields["enab"], true),
      color: descColor(drsh.fields["Clr "]),
      opacity: clamp01(asNum(drsh.fields["Opct"], 75) / 100),
      blend_mode: blendOf(drsh.fields["Md  "], "multiply"),
      angle: asNum(drsh.fields["lagl"], 120),
      distance: Math.max(0, asNum(drsh.fields["Dstn"], 5)),
      size: Math.max(0, asNum(drsh.fields["blur"], 5)),
      spread: clamp01(asNum(drsh.fields["Ckmt"], 0) / 100),
    });
  }

  const irsh = asObjc(f["IrSh"]);
  if (irsh) {
    out.push({
      type: "inner-shadow",
      enabled: asBool(irsh.fields["enab"], true),
      color: descColor(irsh.fields["Clr "]),
      opacity: clamp01(asNum(irsh.fields["Opct"], 75) / 100),
      blend_mode: blendOf(irsh.fields["Md  "], "multiply"),
      angle: asNum(irsh.fields["lagl"], 120),
      distance: Math.max(0, asNum(irsh.fields["Dstn"], 5)),
      size: Math.max(0, asNum(irsh.fields["blur"], 5)),
      choke: clamp01(asNum(irsh.fields["Ckmt"], 0) / 100),
    });
  }

  const orgl = asObjc(f["OrGl"]);
  if (orgl) {
    out.push({
      type: "outer-glow",
      enabled: asBool(orgl.fields["enab"], true),
      color: descColor(orgl.fields["Clr "]),
      opacity: clamp01(asNum(orgl.fields["Opct"], 75) / 100),
      blend_mode: blendOf(orgl.fields["Md  "], "screen"),
      size: Math.max(0, asNum(orgl.fields["blur"], 10)),
      spread: clamp01(asNum(orgl.fields["Ckmt"], 0) / 100),
    });
  }

  const irgl = asObjc(f["IrGl"]);
  if (irgl) {
    out.push({
      type: "inner-glow",
      enabled: asBool(irgl.fields["enab"], true),
      color: descColor(irgl.fields["Clr "]),
      opacity: clamp01(asNum(irgl.fields["Opct"], 75) / 100),
      blend_mode: blendOf(irgl.fields["Md  "], "screen"),
      size: Math.max(0, asNum(irgl.fields["blur"], 10)),
      choke: clamp01(asNum(irgl.fields["Ckmt"], 0) / 100),
    });
  }

  const frfx = asObjc(f["FrFX"]);
  if (frfx) {
    const pos = asEnum(frfx.fields["Styl"]);
    out.push({
      type: "stroke",
      enabled: asBool(frfx.fields["enab"], true),
      color: descColor(frfx.fields["Clr "]),
      opacity: clamp01(asNum(frfx.fields["Opct"], 100) / 100),
      blend_mode: blendOf(frfx.fields["Md  "], "normal"),
      size: Math.max(1, asNum(frfx.fields["Sz  "], 3)),
      position: pos === "InsF" ? "inside" : pos === "CtrF" ? "center" : "outside",
    });
  }

  const sofi = asObjc(f["SoFi"]);
  if (sofi) {
    out.push({
      type: "color-overlay",
      enabled: asBool(sofi.fields["enab"], true),
      color: descColor(sofi.fields["Clr "]),
      opacity: clamp01(asNum(sofi.fields["Opct"], 100) / 100),
      blend_mode: blendOf(sofi.fields["Md  "], "normal"),
    });
  }

  const grfl = asObjc(f["GrFl"]);
  if (grfl) {
    const gradObj = asObjc(grfl.fields["Grad"]);
    const parsed = gradObj ? gradientFromDescriptor(gradObj) : null;
    if (parsed) {
      const shapeTag = asEnum(grfl.fields["Type"]);
      out.push({
        type: "gradient-overlay",
        enabled: asBool(grfl.fields["enab"], true),
        gradient: parsed.gradient,
        opacity: clamp01(asNum(grfl.fields["Opct"], 100) / 100),
        blend_mode: blendOf(grfl.fields["Md  "], "normal"),
        angle: asNum(grfl.fields["Angl"], 90),
        reverse: asBool(grfl.fields["Rvrs"], false),
        shape:
          shapeTag === "Rdl "
            ? "radial"
            : shapeTag === "Angl"
              ? "angle"
              : shapeTag === "Rflc"
                ? "reflected"
                : shapeTag === "Dmnd"
                  ? "diamond"
                  : "linear",
      });
    }
  }

  const chfx = asObjc(f["ChFX"]);
  if (chfx) {
    out.push({
      type: "satin",
      enabled: asBool(chfx.fields["enab"], true),
      color: descColor(chfx.fields["Clr "]),
      opacity: clamp01(asNum(chfx.fields["Opct"], 50) / 100),
      blend_mode: blendOf(chfx.fields["Md  "], "multiply"),
      angle: asNum(chfx.fields["lagl"], 19),
      distance: Math.max(0, asNum(chfx.fields["Dstn"], 11)),
      size: Math.max(0, asNum(chfx.fields["blur"], 14)),
      invert: asBool(chfx.fields["Invr"], true),
    });
  }

  const ebbl = asObjc(f["ebbl"]);
  if (ebbl) {
    out.push({
      type: "bevel-emboss",
      enabled: asBool(ebbl.fields["enab"], true),
      depth: Math.max(0.01, Math.min(10, asNum(ebbl.fields["Dpth"], 100) / 100)),
      size: Math.max(1, asNum(ebbl.fields["blur"], 5)),
      angle: asNum(ebbl.fields["lagl"], 120),
      altitude: asNum(ebbl.fields["Lald"], 30),
      highlight_color: descColor(ebbl.fields["hglC"]),
      highlight_opacity: clamp01(asNum(ebbl.fields["hglO"], 75) / 100),
      shadow_color: descColor(ebbl.fields["sdwC"]),
      shadow_opacity: clamp01(asNum(ebbl.fields["sdwO"], 75) / 100),
    });
  }

  return out;
}

/** Reads a Photoshop Layer Styles (`.asl`) file. */
export function parseAsl(bytes: Uint8Array): ParsedStyle[] {
  const r = new Reader(bytes);
  if (r.remaining < 12) throw new Error("Not a Photoshop Layer Styles (.asl) file.");
  const ver = r.u16();
  if (ver !== 2 || r.ascii(4) !== "8BSL") throw new Error("Not a Photoshop Layer Styles (.asl) file.");
  r.u16(); // sub-version (3)
  const count = Math.min(r.u32(), MAX_ITEMS);
  const out: ParsedStyle[] = [];

  for (let i = 0; i < count && r.remaining >= 4; i++) {
    const len = r.u32();
    const padded = (len + 3) & ~3;
    const end = r.pos + padded;
    if (r.pos + len > bytes.byteLength) throw new Error("Truncated ASL style record.");
    const descVer = r.u32();
    if (descVer === 16) {
      const styleDesc = readDescriptor(r);
      const name = asStr(styleDesc.fields["Nm  "], `Style ${i + 1}`).trim() || `Style ${i + 1}`;
      // Second descriptor in an ASL entry holds the effects (`Styl` -> `Lefx`), or directly on first.
      let lefx = asObjc(styleDesc.fields["Lefx"]);
      if (!lefx && r.pos + 4 < r.pos + len && r.pos + 8 <= end) {
        const ver2 = r.u32();
        if (ver2 === 16) {
          const d2 = readDescriptor(r);
          lefx = asObjc(d2.fields["Lefx"]);
        }
      }
      const effects = lefx ? effectsFromDescriptor(lefx) : [];
      if (effects.length > 0) out.push({ name, effects });
    }
    r.pos = Math.min(end, bytes.byteLength);
  }
  if (out.length === 0) throw new Error("No supported layer styles found in this ASL file.");
  return out;
}
