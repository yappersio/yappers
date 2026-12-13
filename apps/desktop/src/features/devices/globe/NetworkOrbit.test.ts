import { expect, it, vi } from "vitest";
import { launchOrbit } from "./NetworkOrbit";

it("reports a terminal renderer failure once and starts fresh on Retry", async () => {
  const failed = vi.fn();
  const gpu = vi.fn().mockRejectedValue(new Error("import"));
  const gl = vi.fn().mockRejectedValueOnce(new Error("context")).mockResolvedValue(undefined);
  await launchOrbit(gpu, gl, failed);
  expect(failed).toHaveBeenCalledOnce();
  await launchOrbit(gpu, gl, failed);
  expect(gl).toHaveBeenCalledTimes(2);
  expect(failed).toHaveBeenCalledOnce();
});

it("also catches a later WebGPU failure followed by a rejected WebGL import", async () => {
  const failed = vi.fn();
  let lost!: () => Promise<void>;
  await launchOrbit(async (onFailure) => { lost = onFailure; }, async () => { throw new Error("import"); }, failed);
  await lost();
  expect(failed).toHaveBeenCalledOnce();
});
