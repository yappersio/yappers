import { expect, it } from "vitest";
import { readLastTextChannel, writeLastTextChannel } from "./lastTextChannel";

function memoryStorage(initial: Record<string, string> = {}, failWrites = false) {
  const values = new Map(Object.entries(initial));
  return {
    getItem: (key: string) => values.get(key) ?? null,
    setItem: (key: string, value: string) => {
      if (failWrites) throw new Error("blocked");
      values.set(key, value);
    },
  };
}

it("remembers the last text channel per Space on this device", () => {
  const storage = memoryStorage();
  writeLastTextChannel("space-a", "chat-1", storage);
  writeLastTextChannel("space-b", "chat-2", storage);
  writeLastTextChannel("space-a", "chat-3", storage);
  expect(readLastTextChannel("space-a", storage)).toBe("chat-3");
  expect(readLastTextChannel("space-b", storage)).toBe("chat-2");
  expect(readLastTextChannel("space-c", storage)).toBeNull();
});

it("ignores unreadable or malformed stored text", () => {
  const malformed = { getItem: () => "{", setItem: () => undefined };
  expect(readLastTextChannel("space", malformed)).toBeNull();
  const wrong = { getItem: () => JSON.stringify({ space: 4 }), setItem: () => undefined };
  expect(readLastTextChannel("space", wrong)).toBeNull();
  expect(readLastTextChannel("space", null)).toBeNull();
});

it("keeps only the most recent 64 Spaces and tolerates a blocked write", () => {
  const storage = memoryStorage();
  for (let index = 0; index < 70; index += 1) writeLastTextChannel(`space-${index}`, `chat-${index}`, storage);
  expect(readLastTextChannel("space-0", storage)).toBeNull();
  expect(readLastTextChannel("space-69", storage)).toBe("chat-69");
  expect(() => writeLastTextChannel("space", "chat", memoryStorage({}, true))).not.toThrow();
});
