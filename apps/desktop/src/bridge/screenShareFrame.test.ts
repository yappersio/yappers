import { describe, expect, it } from "vitest";

import {
  encodeFrameBatch,
  encodeFrameMessage,
  FRAME_BATCH_MAX_BYTES,
  FRAME_HEADER_BYTES,
  FRAME_BATCH_HEADER_BYTES,
  MAX_FRAME_BATCH_RECORDS,
  MAX_PUSH_BATCH_RECORDS,
  readFrameBatch,
  readFrameBatchNumber,
  readFrameMessage,
  type FrameHeader,
} from "./screenShareFrame";

const header: FrameHeader = {
  keyframe: true,
  codec: "h264_annexb",
  track: "camera",
  encoding: 1,
  temporal: 2,
  generation: 18_446_744_073_709_551_615n,
  sequence: 42,
  timestampUs: 1_234_567,
  captureUnixUs: 1_700_000_000_000_000,
};

describe("the frame message", () => {
  it("reads back as written", () => {
    const message = encodeFrameMessage(header, new Uint8Array([9, 8, 7]));
    expect(message.byteLength).toBe(FRAME_HEADER_BYTES + 3);
    const frame = readFrameMessage(message);
    expect(frame?.header).toEqual(header);
    expect(frame?.payloadOffset).toBe(FRAME_HEADER_BYTES);
  });

  it("has the documented 40-byte layout", () => {
    const message = new Uint8Array(encodeFrameMessage(header, new Uint8Array()));
    expect([...message.slice(0, 8)]).toEqual([1, 1, 2, 1, 1, 2, 0, 0]);
    expect(new DataView(message.buffer).getBigUint64(8, true)).toBe(header.generation);
    expect(new DataView(message.buffer).getBigUint64(16, true)).toBe(42n);
    expect(new DataView(message.buffer).getBigUint64(24, true)).toBe(1_234_567n);
    expect(new DataView(message.buffer).getBigUint64(32, true)).toBe(1_700_000_000_000_000n);
  });

  it("refuses a frame of a track or encoding it does not know", () => {
    const good = encodeFrameMessage(header, new Uint8Array([1]));
    for (const [at, value] of [
      [0, 2],
      [1, 2],
      [3, 0],
      [3, 3],
      [4, 2],
      [6, 1],
    ] as const) {
      const bad = new Uint8Array(good.slice(0));
      bad[at] = value;
      expect(readFrameMessage(bad.buffer), `byte ${at} = ${value}`).toBeNull();
    }
    expect(readFrameMessage(good.slice(0, FRAME_HEADER_BYTES - 1))).toBeNull();
  });
});

describe("the frame batch", () => {
  it("reads back as written", () => {
    const first = encodeFrameMessage(header, new Uint8Array([1, 2]));
    const second = encodeFrameMessage({ ...header, track: "screen", encoding: 0 }, new Uint8Array([3]));
    const batch = encodeFrameBatch(9, [
      { subscription: 0, message: first },
      { subscription: 4, message: second },
    ]);
    expect([...new Uint8Array(batch, 0, 8)]).toEqual([1, 0, 0, 0, 9, 0, 0, 0]);
    const read = readFrameBatch(batch);
    expect(read?.number).toBe(9);
    expect(read?.records.map((record) => record.subscription)).toEqual([0, 4]);
    const record = read!.records[1];
    const frame = readFrameMessage(batch, record.messageOffset, record.messageLength);
    expect(frame?.header.track).toBe("screen");
    expect(new Uint8Array(batch, record.messageOffset + frame!.payloadOffset, 1)).toEqual(
      new Uint8Array([3]),
    );
  });

  it("refuses a malformed or oversized batch whole", () => {
    const frame = encodeFrameMessage(header, new Uint8Array([1]));
    const good = new Uint8Array(encodeFrameBatch(0, [{ subscription: 0, message: frame }]));
    expect(readFrameBatch(good.slice(0, FRAME_BATCH_HEADER_BYTES - 1).buffer)).toBeNull();
    const wrongVersion = good.slice(0);
    wrongVersion[0] = 2;
    expect(readFrameBatch(wrongVersion.buffer)).toBeNull();
    const reserved = good.slice(0);
    reserved[2] = 1;
    expect(readFrameBatch(reserved.buffer)).toBeNull();
    const torn = good.slice(0);
    torn[12] = 200;
    expect(readFrameBatch(torn.buffer)).toBeNull();
    expect(readFrameBatchNumber(torn.buffer)).toBe(0);
    const tooLong = new Uint8Array(FRAME_BATCH_MAX_BYTES + 1);
    expect(readFrameBatch(tooLong.buffer)).toBeNull();
    const many = Array.from({ length: MAX_PUSH_BATCH_RECORDS + 1 }, () => ({
      subscription: 0,
      message: frame,
    }));
    expect(() => encodeFrameBatch(0, many)).toThrow();
    expect(readFrameBatch(encodeFrameBatch(0, []).slice(0))).toEqual({ number: 0, records: [] });
  });

  it("refuses a viewer batch past its record bound and still reads its number", () => {
    const frame = encodeFrameMessage(header, new Uint8Array([1]));
    const records = Array.from({ length: MAX_FRAME_BATCH_RECORDS + 1 }, () => frame);
    const bytes = FRAME_BATCH_HEADER_BYTES + records.length * (8 + frame.byteLength);
    const message = new ArrayBuffer(bytes);
    const view = new DataView(message);
    view.setUint8(0, 1);
    view.setUint32(4, 42, true);
    let at = FRAME_BATCH_HEADER_BYTES;
    for (const record of records) {
      view.setUint32(at, 1, true);
      view.setUint32(at + 4, record.byteLength, true);
      new Uint8Array(message, at + 8, record.byteLength).set(new Uint8Array(record));
      at += 8 + record.byteLength;
    }
    expect(readFrameBatch(message)).toBeNull();
    expect(readFrameBatchNumber(message)).toBe(42);
  });
});
