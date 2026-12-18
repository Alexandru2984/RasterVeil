import { describe, expect, it } from "vitest";
import { parseAse, parseAsl, parseGrd, parsePat, serializeAse } from "./adobePresets";

/** Small big-endian binary writer for constructing synthetic Photoshop fixtures. */
class Writer {
  buf: number[] = [];
  u8(v: number) {
    this.buf.push(v & 0xff);
  }
  u16(v: number) {
    this.buf.push((v >> 8) & 0xff, v & 0xff);
  }
  u32(v: number) {
    this.buf.push((v >>> 24) & 0xff, (v >>> 16) & 0xff, (v >>> 8) & 0xff, v & 0xff);
  }
  f64(v: number) {
    const b = new ArrayBuffer(8);
    new DataView(b).setFloat64(0, v, false);
    this.buf.push(...new Uint8Array(b));
  }
  ascii(s: string) {
    for (let i = 0; i < s.length; i++) this.buf.push(s.charCodeAt(i));
  }
  unicode(s: string) {
    this.u32(s.length + 1);
    for (let i = 0; i < s.length; i++) this.u16(s.charCodeAt(i));
    this.u16(0);
  }
  pascal(s: string) {
    this.u8(s.length);
    this.ascii(s);
  }
  key(k: string) {
    if (k.length === 4) {
      this.u32(0);
      this.ascii(k);
    } else {
      this.u32(k.length);
      this.ascii(k);
    }
  }
  bytes(arr: number[] | Uint8Array) {
    for (const x of arr) this.buf.push(x);
  }
  done(): Uint8Array {
    return new Uint8Array(this.buf);
  }
}

describe("adobePresets", () => {
  it("round-trips RGB swatches via ASE", () => {
    const orig = [
      { name: "Crimson", color: [0.85, 0.1, 0.2] as [number, number, number] },
      { name: "Ocean", color: [0.05, 0.45, 0.9] as [number, number, number] },
    ];
    const bytes = serializeAse(orig);
    const parsed = parseAse(bytes);
    expect(parsed).toHaveLength(2);
    expect(parsed[0]!.name).toBe("Crimson");
    expect(parsed[0]!.color[0]).toBeCloseTo(0.85, 4);
    expect(parsed[1]!.name).toBe("Ocean");
    expect(parsed[1]!.color[2]).toBeCloseTo(0.9, 4);
  });

  it("parses Photoshop GRD v3 binary gradients", () => {
    const w = new Writer();
    w.ascii("8BGR");
    w.u16(3); // version 3
    w.u16(1); // 1 gradient
    w.pascal("Sunset");
    w.u16(2); // 2 color stops
    // Stop 0: red at 0
    w.u32(0);
    w.u32(50);
    w.u16(0); // RGB
    w.u16(65535);
    w.u16(0);
    w.u16(0);
    w.u16(0);
    w.u16(0);
    // Stop 1: yellow at 4096
    w.u32(4096);
    w.u32(50);
    w.u16(0);
    w.u16(65535);
    w.u16(65535);
    w.u16(0);
    w.u16(0);
    w.u16(0);
    // 2 opacity stops
    w.u16(2);
    w.u32(0);
    w.u32(50);
    w.u16(255);
    w.u32(4096);
    w.u32(50);
    w.u16(128);
    w.u16(0); // expansion
    const res = parseGrd(w.done());
    expect(res).toHaveLength(1);
    expect(res[0]!.name).toBe("Sunset");
    expect(res[0]!.gradient.color_stops[0]!.color).toEqual([1, 0, 0]);
    expect(res[0]!.gradient.color_stops[1]!.color).toEqual([1, 1, 0]);
    expect(res[0]!.gradient.opacity_stops[1]!.opacity).toBeCloseTo(128 / 255, 3);
  });

  it("parses Photoshop PAT 8BPT patterns (uncompressed RGB)", () => {
    const w = new Writer();
    w.ascii("8BPT");
    w.u16(1);
    w.u32(1); // 1 pattern
    w.u32(1); // pat version
    w.u32(3); // RGB mode
    w.u16(2); // height
    w.u16(2); // width
    w.unicode("RedTile");
    w.pascal("id-1");

    const vmal = new Writer();
    vmal.u32(0); // top
    vmal.u32(0); // left
    vmal.u32(2); // bottom
    vmal.u32(2); // right
    vmal.u32(3); // 3 channels (R, G, B)
    for (const val of [220, 40, 10]) {
      vmal.u32(1); // written
      const ch = new Writer();
      ch.u32(8); // depth
      ch.u32(0);
      ch.u32(0);
      ch.u32(2);
      ch.u32(2);
      ch.u16(8);
      ch.u8(0); // raw
      ch.bytes([val, val, val, val]);
      const chBytes = ch.done();
      vmal.u32(chBytes.length);
      vmal.bytes(chBytes);
    }
    const vmalBytes = vmal.done();
    w.u32(3); // VMAL version
    w.u32(vmalBytes.length);
    w.bytes(vmalBytes);

    const pats = parsePat(w.done());
    expect(pats).toHaveLength(1);
    expect(pats[0]!.name).toBe("RedTile");
    expect(pats[0]!.width).toBe(2);
    expect(pats[0]!.height).toBe(2);
    expect(Array.from(pats[0]!.rgba.slice(0, 4))).toEqual([220, 40, 10, 255]);
  });

  it("parses Photoshop ASL layer styles with Drop Shadow & Stroke descriptors", () => {
    const style = new Writer();
    style.u32(16); // desc ver
    style.unicode("");
    style.key("Styl");
    style.u32(2); // Nm + Lefx
    style.key("Nm  ");
    style.ascii("TEXT");
    style.unicode("Soft Card");

    style.key("Lefx");
    style.ascii("Objc");
    style.unicode("");
    style.key("Lefx");
    style.u32(1); // DrSh
    style.key("DrSh");
    style.ascii("Objc");
    style.unicode("");
    style.key("DrSh");
    style.u32(4); // enab, Opct, Dstn, blur
    style.key("enab");
    style.ascii("bool");
    style.u8(1);
    style.key("Opct");
    style.ascii("UntF");
    style.ascii("#Prc");
    style.f64(60);
    style.key("Dstn");
    style.ascii("UntF");
    style.ascii("#Pxl");
    style.f64(8);
    style.key("blur");
    style.ascii("UntF");
    style.ascii("#Pxl");
    style.f64(12);

    const styleBytes = style.done();
    const w = new Writer();
    w.u16(2);
    w.ascii("8BSL");
    w.u16(3);
    w.u32(1);
    w.u32(styleBytes.length);
    w.bytes(styleBytes);
    while (w.buf.length % 4 !== 0) w.u8(0);

    const styles = parseAsl(w.done());
    expect(styles).toHaveLength(1);
    expect(styles[0]!.name).toBe("Soft Card");
    expect(styles[0]!.effects[0]).toMatchObject({
      type: "drop-shadow",
      enabled: true,
      opacity: 0.6,
      distance: 8,
      size: 12,
    });
  });

  it("rejects malformed preset files cleanly", () => {
    expect(() => parseAse(new Uint8Array([1, 2, 3]))).toThrow();
    expect(() => parseGrd(new Uint8Array([1, 2, 3]))).toThrow();
    expect(() => parsePat(new Uint8Array([1, 2, 3]))).toThrow();
    expect(() => parseAsl(new Uint8Array([1, 2, 3]))).toThrow();
  });
});
