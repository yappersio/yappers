import { expect, it, vi } from "vitest";

const { readFileSync } = await vi.importActual<{ readFileSync(path: URL, encoding: "utf8"): string }>("node:fs");
const native = (file: string) => readFileSync(new URL("../../src-tauri/" + file, import.meta.url), "utf8");
const android = "gen/android/app/src/main/java/io/yappers/app/";

it("sends DNS from Android link properties on startup, network change and loss without exposing addresses to JS", () => {
  const monitor = native(android + "AndroidNetworkMonitor.kt");
  expect(monitor).toContain("properties?.dnsServers");
  expect(monitor).toContain("manager.getLinkProperties(it)");
  expect(monitor).toContain("if (current == network) route(properties)");
  expect(monitor).toContain("current = null; publish(null); route(null)");
  expect(monitor).not.toMatch(/\.put\("dns/i);
  expect(native(android + "MainActivity.kt")).toContain("nativeNetworkChanged(servers: String)");
});

it("keeps the DNS snapshot even before the first account endpoint is running", () => {
  const callback = native("src/android_network.rs").split("fn Java_io_yappers_app_MainActivity_nativeNetworkChanged")[1];
  expect(callback).toContain("hub_net::set_android_dns");
  expect(callback.indexOf("hub_net::set_android_dns")).toBeLessThan(callback.indexOf("APP"));
});
