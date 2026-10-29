import { expect, it } from "vitest";
import { pixelTitle } from "./pixelFace";

it("keeps every Latin/Turkish glyph on the cell grid with no clipped accents or descenders", () => {
  const alphabet = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789ğışçöüĞİŞÇÖÜ";
  for (const char of alphabet) {
    const glyph = pixelTitle(char);
    const points = [...glyph.path.matchAll(/M(\d+) (\d+)h1v1h-1z/g)];
    expect(points.length, char).toBeGreaterThan(5);
    expect(points.every(([, x, y]) => +x < glyph.width && +y < glyph.height), char).toBe(true);
  }
  expect(pixelTitle("Eşik")).toEqual(pixelTitle("Es\u0327ik"));
  for (const [a, b] of [["ğ", "g"], ["ı", "i"], ["İ", "I"], ["ş", "s"], ["ç", "c"],
    ["ö", "o"], ["ü", "u"], ["0", "O"], ["1", "l"], ["l", "I"]])
    expect(pixelTitle(a).path).not.toEqual(pixelTitle(b).path);
  expect(pixelTitle("Home").width).toBe(26);
});
