import { afterEach, expect, it, vi } from "vitest";
import { appliedAppearanceStore } from "../shared/theme/applyAppearance";
import { mobileSpaceSwitchActive, playMobileSpaceSwitch } from "./mobileSpaceSwitch";

const { release } = vi.hoisted(() => ({ release: vi.fn() }));
vi.mock("../shared/ui/motion/ambientPolicy", () => ({ holdAmbient: () => release }));
vi.mock("./mobileSpring", () => ({ mobileReducedMotion: () => false }));
vi.mock("./mobileHaptic", () => ({ mobileHaptic: vi.fn() }));
vi.mock("../shared/theme/mobileKit", () => ({
  activeMobileKit: () => ({
    spaceSwitch: () => ({ coverAt: 220, done: new Promise<void>(() => {}) }),
  }),
}));

const initial = appliedAppearanceStore.getState();
afterEach(() => {
  appliedAppearanceStore.setState(initial);
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

it("removes the old look immediately and still navigates once", () => {
  vi.useFakeTimers();
  const layer = { remove: vi.fn(), setAttribute: vi.fn() };
  vi.stubGlobal("document", { createElement: () => layer, body: { append: vi.fn() } });
  vi.stubGlobal("window", { setTimeout, clearTimeout, addEventListener: vi.fn(), removeEventListener: vi.fn() });
  const navigate = vi.fn();
  expect(playMobileSpaceSwitch({ label: "Space" }, null, "/space", navigate)).toBe(true);
  expect(layer.remove).not.toHaveBeenCalled();
  const effective = initial.effective.look === "sky-light"
    ? { ...initial.effective, experience: "horizon", look: "horizon-dark", scheme: "dark" } as const
    : { ...initial.effective, experience: "sky", look: "sky-light", scheme: "light" } as const;
  appliedAppearanceStore.setState({ effective });
  expect(layer.remove).toHaveBeenCalledOnce();
  expect(release).toHaveBeenCalledOnce();
  vi.runAllTimers();
  expect(navigate).toHaveBeenCalledOnce();
  expect(release).toHaveBeenCalledOnce();
});

it("leaves one cover and only navigates to the most recent Space", () => {
  vi.useFakeTimers();
  const remove = vi.fn();
  vi.stubGlobal("document", { createElement: () => ({ remove, setAttribute: vi.fn() }), body: { append: vi.fn() } });
  vi.stubGlobal("window", { setTimeout, clearTimeout, addEventListener: vi.fn(), removeEventListener: vi.fn() });
  const earlier = vi.fn(), latest = vi.fn();
  playMobileSpaceSwitch({ label: "One" }, null, "/one", earlier);
  playMobileSpaceSwitch({ label: "Two" }, null, "/two", latest);
  expect(mobileSpaceSwitchActive()).toBe(true);
  expect(remove).toHaveBeenCalledOnce();
  vi.runAllTimers();
  expect(earlier).not.toHaveBeenCalled();
  expect(latest).toHaveBeenCalledOnce();
  expect(mobileSpaceSwitchActive()).toBe(false);
});
