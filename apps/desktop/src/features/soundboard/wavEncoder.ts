// The upload's trimmed window as a WAV file, pure (design 2026-11-18 soundboard.md 4.2: the UI
// trims first, the host enforces the same bound). The host refuses any source longer than five
// seconds before decoding it, so the webview cuts the chosen window out of its own decode and
// sends only that, as 16-bit PCM at the file's sample rate, mono or two channels at most.

/** At most this many channels go into the WAV; any further ones are dropped. */
export const WAV_MAX_CHANNELS = 2;

/** The samples of `channels` from `startMs` to `endMs`, at `sampleRate`. */
export function sliceChannels(
  channels: readonly Float32Array[],
  sampleRate: number,
  startMs: number,
  endMs: number,
): Float32Array[] {
  const length = channels[0]?.length ?? 0;
  const from = Math.min(Math.max(Math.round((startMs * sampleRate) / 1000), 0), length);
  const to = Math.min(Math.max(Math.round((endMs * sampleRate) / 1000), from), length);
  return channels.slice(0, WAV_MAX_CHANNELS).map((channel) => channel.subarray(from, to));
}

function writeText(view: DataView, offset: number, text: string): void {
  for (let index = 0; index < text.length; index += 1) view.setUint8(offset + index, text.charCodeAt(index));
}

/**
 * A RIFF/WAVE file of `channels` (one or two, equally long, samples in -1..1, clipped beyond) at
 * `sampleRate`: 16-bit little-endian PCM, interleaved.
 */
export function encodeWav(channels: readonly Float32Array[], sampleRate: number): Uint8Array {
  const used = channels.slice(0, WAV_MAX_CHANNELS);
  const count = Math.max(used.length, 1);
  const frames = used[0]?.length ?? 0;
  const dataBytes = frames * count * 2;
  const view = new DataView(new ArrayBuffer(44 + dataBytes));
  writeText(view, 0, "RIFF");
  view.setUint32(4, 36 + dataBytes, true);
  writeText(view, 8, "WAVE");
  writeText(view, 12, "fmt ");
  view.setUint32(16, 16, true);
  view.setUint16(20, 1, true);
  view.setUint16(22, count, true);
  view.setUint32(24, sampleRate, true);
  view.setUint32(28, sampleRate * count * 2, true);
  view.setUint16(32, count * 2, true);
  view.setUint16(34, 16, true);
  writeText(view, 36, "data");
  view.setUint32(40, dataBytes, true);
  let offset = 44;
  for (let frame = 0; frame < frames; frame += 1) {
    for (let channel = 0; channel < count; channel += 1) {
      const sample = Math.min(Math.max(used[channel]?.[frame] ?? 0, -1), 1);
      view.setInt16(offset, sample < 0 ? Math.round(sample * 0x8000) : Math.round(sample * 0x7fff), true);
      offset += 2;
    }
  }
  return new Uint8Array(view.buffer);
}
