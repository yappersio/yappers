import { describe, expect, it } from "vitest";

import catalog from "../../../src-tauri/assets/activity-catalog.json";

const names = catalog.entries.flatMap(({ id, name, matches }) =>
  [id.replace(/^app\./, ""), name, ...matches].map((value) =>
    value.trim().toLowerCase().replace(/\.(exe|app)$/, ""),
  ),
);

describe("bundled activity detection", () => {
  it.each([
    ["browsers", [
      "chrome", "google chrome", "chromium", "firefox", "edge", "msedge", "microsoft edge",
      "brave", "brave browser", "safari", "opera", "opera gx", "vivaldi", "arc",
    ]],
    ["background tools, chat and meetings", [
      "steam", "discord", "slack", "zoom", "zoom.us", "teams", "ms-teams", "webex", "docker desktop",
    ]],
    ["game launchers", ["leagueclient", "leagueclientux", "minecraftlauncher", "ffxivboot"]],
  ] as const)("does not automatically share %s", (_, excluded) => {
    expect(excluded.filter((name) => names.includes(name))).toEqual([]);
  });

  it("still recognizes the games themselves", () => {
    const games = catalog.entries.filter(({ kind }) => kind === "playing").flatMap(({ matches }) => matches);
    expect(games).toEqual(expect.arrayContaining(["league of legends.exe", "minecraft.exe", "ffxiv_dx11.exe"]));
  });
});
