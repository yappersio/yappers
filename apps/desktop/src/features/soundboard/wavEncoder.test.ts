import { describe, expect, it } from "vitest";

import { encodeWav, sliceChannels } from "./wavEncoder";

const text = (bytes: Uint8Array, from: number, to: number) => String.fromCharCode(...bytes.subarray(from, to));

describe("encodeWav", () => {
  it("writes a 16-bit PCM RIFF header and interleaved, clipped samples", () => {
    const wav = encodeWav([new Float32Array([0, 1, -1]), new Float32Array([0.5, 2, -2])], 48_000);
    const view = new DataView(wav.buffer);
    expect(text(wav, 0, 4)).toBe("RIFF");
    expect(text(wav, 8, 16)).toBe("WAVEfmt ");
    expect(view.getUint32(4, true)).toBe(36 + 12);
    expect(view.getUint16(20, true)).toBe(1);
    expect(view.getUint16(22, true)).toBe(2);
    expect(view.getUint32(24, true)).toBe(48_000);
    expect(view.getUint32(28, true)).toBe(48_000 * 4);
    expect(view.getUint16(32, true)).toBe(4);
    expect(view.getUint16(34, true)).toBe(16);
    expect(text(wav, 36, 40)).toBe("data");
    expect(view.getUint32(40, true)).toBe(12);
    const samples = Array.from({ length: 6 }, (_, index) => view.getInt16(44 + index * 2, true));
    expect(samples).toEqual([0, 16384, 32767, 32767, -32768, -32768]);
  });

  it("keeps two channels at most", () => {
    const one = new Float32Array([0.25]);
    const wav = encodeWav([one, one, one], 22_050);
    expect(new DataView(wav.buffer).getUint16(22, true)).toBe(2);
    expect(wav.length).toBe(44 + 4);
  });
});

describe("sliceChannels", () => {
  it("cuts the window in samples, inside the decode", () => {
    const channel = Float32Array.from({ length: 1_000 }, (_, index) => index);
    const [cut] = sliceChannels([channel], 1_000, 200, 450);
    expect(cut!.length).toBe(250);
    expect(cut![0]).toBe(200);
    expect(sliceChannels([channel], 1_000, 900, 5_000)[0]!.length).toBe(100);
  });
});
