import { expect, it } from "vitest";
import { after, loudness, wav } from "./dictation";

it("writes a WAV file of one channel", () => {
  const b = wav(new Float32Array([0, 1, -1, 2]));
  const v = new DataView(b.buffer);
  const text = (at: number, n: number) => String.fromCharCode(...b.slice(at, at + n));
  expect([text(0, 4), text(8, 8), text(36, 4)]).toEqual(["RIFF", "WAVEfmt ", "data"]);
  expect([v.getUint32(4, true), v.getUint16(22, true), v.getUint32(24, true)]).toEqual([b.length - 8, 1, 16_000]);
  expect(v.getUint32(40, true)).toBe(8);
  // Louder than there is room for stays at the loudest.
  expect([0, 1, 2, 3].map((i) => v.getInt16(44 + i * 2, true))).toEqual([0, 32767, -32767, 32767]);
});

it("keeps words apart, and only words", () => {
  expect(after("Fix", "the price.")).toBe(" the price.");
  expect(after("Fix ", "the price.")).toBe("the price.");
  expect(after("", "Fix")).toBe("Fix");
  expect(after("see @", "cart")).toBe("cart");
  expect(after("(", "maybe")).toBe("maybe");
});

it("tells speech from silence", () => {
  expect(loudness(new Float32Array(8))).toBe(0);
  expect(loudness(new Float32Array([0.5, -0.5]))).toBeCloseTo(0.5);
  expect(loudness(new Float32Array())).toBe(0);
});
