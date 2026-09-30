import { describe, expect, it } from "vitest";

import {
  encodeFrameMessage,
  FRAME_HEADER_BYTES,
  readFrameMessage,
  writeFrameHeader,
  type FrameHeader,
} from "./screenShareFrame";

const header: FrameHeader = {
  keyframe: true,
  codec: "h264_annexb",
  generation: 0x0102_0304_0506_0708n,
  sequence: 5,
  timestampUs: 165_000,
};

describe("the frame message", () => {
  it("lays the header out as the Rust side reads it", () => {
    const message = encodeFrameMessage(header, new Uint8Array([9, 8, 7]));
    expect(message.byteLength).toBe(FRAME_HEADER_BYTES + 3);
    const bytes = new Uint8Array(message);
    expect([...bytes.slice(0, 4)]).toEqual([1, 1, 2, 0]);
    expect([...bytes.slice(4, 12)]).toEqual([8, 7, 6, 5, 4, 3, 2, 1]);
    expect([...bytes.slice(12, 20)]).toEqual([5, 0, 0, 0, 0, 0, 0, 0]);
    // 165 000 = 0x028488, little-endian.
    expect([...bytes.slice(20, 28)]).toEqual([0x88, 0x84, 0x02, 0, 0, 0, 0, 0]);
    expect([...bytes.slice(28)]).toEqual([9, 8, 7]);
  });

  it("reads back what it wrote, for both codecs and both frame kinds", () => {
    for (const codec of ["h264_annexb", "vp8"] as const) {
      for (const keyframe of [true, false]) {
        const written: FrameHeader = { ...header, codec, keyframe, generation: 2n ** 64n - 1n };
        const message = encodeFrameMessage(written, new Uint8Array([1]));
        expect(readFrameMessage(message)).toEqual({ header: written, payloadOffset: 28 });
      }
    }
  });

  it("writes a header into a buffer the caller allocated", () => {
    const message = new ArrayBuffer(FRAME_HEADER_BYTES + 2);
    new Uint8Array(message, FRAME_HEADER_BYTES).set([4, 2]);
    writeFrameHeader(new DataView(message), { ...header, codec: "vp8", keyframe: false });
    const read = readFrameMessage(message);
    expect(read?.header.codec).toBe("vp8");
    expect(read?.header.keyframe).toBe(false);
    expect([...new Uint8Array(message, read?.payloadOffset)]).toEqual([4, 2]);
  });

  it("refuses to write what does not fit the fields", () => {
    const view = new DataView(new ArrayBuffer(FRAME_HEADER_BYTES));
    expect(() => writeFrameHeader(view, { ...header, sequence: -1 })).toThrow(RangeError);
    expect(() => writeFrameHeader(view, { ...header, sequence: 1.5 })).toThrow(RangeError);
    expect(() =>
      writeFrameHeader(view, { ...header, timestampUs: Number.MAX_SAFE_INTEGER + 1 }),
    ).toThrow(RangeError);
    expect(() => writeFrameHeader(view, { ...header, generation: -1n })).toThrow(RangeError);
    expect(() => writeFrameHeader(view, { ...header, generation: 2n ** 64n })).toThrow(RangeError);
    expect(() =>
      writeFrameHeader(new DataView(new ArrayBuffer(FRAME_HEADER_BYTES - 1)), header),
    ).toThrow(RangeError);
  });

  it("takes a message that is no frame message for none", () => {
    const good = encodeFrameMessage(header, new Uint8Array([1]));
    expect(readFrameMessage(new ArrayBuffer(0))).toBeNull();
    expect(readFrameMessage(good.slice(0, FRAME_HEADER_BYTES - 1))).toBeNull();

    const broken = (change: (bytes: Uint8Array, view: DataView) => void): ArrayBuffer => {
      const copy = good.slice(0);
      change(new Uint8Array(copy), new DataView(copy));
      return copy;
    };
    expect(readFrameMessage(broken((bytes) => (bytes[0] = 2)))).toBeNull();
    expect(readFrameMessage(broken((bytes) => (bytes[1] = 0b10)))).toBeNull();
    expect(readFrameMessage(broken((bytes) => (bytes[3] = 1)))).toBeNull();
    for (const code of [0, 1, 4, 255]) {
      expect(readFrameMessage(broken((bytes) => (bytes[2] = code)))).toBeNull();
    }
    // A sequence or a timestamp a JS number cannot hold exactly.
    expect(
      readFrameMessage(broken((_bytes, view) => view.setBigUint64(12, 2n ** 53n, true))),
    ).toBeNull();
    expect(
      readFrameMessage(broken((_bytes, view) => view.setBigUint64(20, 2n ** 64n - 1n, true))),
    ).toBeNull();
  });

  it("reads a header alone as a frame with no payload", () => {
    const message = encodeFrameMessage(header, new Uint8Array(0));
    expect(message.byteLength).toBe(FRAME_HEADER_BYTES);
    expect(readFrameMessage(message)?.payloadOffset).toBe(FRAME_HEADER_BYTES);
  });
});
