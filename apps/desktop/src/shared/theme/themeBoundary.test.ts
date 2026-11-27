import { describe, expect, it } from "vitest";

// Feature, app and phone code never branches on a look. These source scans
// catch the two shapes that used to leak: a look-id string literal and a
// direct import from a pack folder. A pack's own folder, the registry and the
// shared theme tables are outside the scan.

const sources = import.meta.glob<string>([
  "../../features/**/*.{ts,tsx}",
  "../../app/**/*.{ts,tsx}",
  "../../mobile/**/*.{ts,tsx}",
], { query: "?raw", import: "default", eager: true });

const LOOK_ID = /["'](sky|night|lens|horizon|pixel|relay|terminal)["']/g;
const PACK_IMPORT = /(?:from|import)\s*\(?\s*["'][^"']*shared\/experiences\//g;

/**
 * Real non-look uses of these words: a greeting period ("Good night"), the
 * relay glossary term and the diagnostics snapshot's `relay` field.
 */
const ALLOWED_WORDS: Readonly<Record<string, readonly string[]>> = {
  "features/home/HomeRoute.tsx": ["night"],
  "mobile/MobileHome.tsx": ["night"],
  "features/settings/SettingsNetworkSection.tsx": ["relay"],
  "features/settings/diagnosticsModel.ts": ["relay"],
  // The media path value ("direct" | "relay"), not the Relay look.
  "features/calls/CallTile.tsx": ["relay"],
  "features/screenShare/watchController.ts": ["relay"],
  // The connection path value in the Devices orbit and list, not the Relay look.
  "features/devices/ConnectedPeers.tsx": ["relay"],
  "features/devices/globe/globeModel.ts": ["relay"],
  "features/devices/globe/orbitScene.ts": ["relay"],
  "features/devices/globe/webgpu/renderer.ts": ["relay"],
};

function relative(key: string): string {
  return key.replace(/^(\.\.\/)+/, "");
}

function productionSources(): [string, string][] {
  return Object.entries(sources).filter(([path]) =>
    !/\.(test|spec)\.(ts|tsx)$/.test(path) && !path.includes("/test/"));
}

describe("theme boundary", () => {
  it("keeps look id strings out of feature, app and phone code", () => {
    const leaks: string[] = [];
    for (const [path, source] of productionSources()) {
      const file = relative(path);
      const allowed = ALLOWED_WORDS[file] ?? [];
      for (const match of source.matchAll(LOOK_ID)) {
        if (allowed.includes(match[1]!)) continue;
        const line = source.slice(0, match.index).split("\n").length;
        leaks.push(`${file}:${line}: ${match[0]}`);
      }
    }
    expect(leaks).toEqual([]);
  });

  it("keeps direct pack imports out of feature, app and phone code", () => {
    const leaks: string[] = [];
    for (const [path, source] of productionSources()) {
      for (const match of source.matchAll(PACK_IMPORT)) {
        const line = source.slice(0, match.index).split("\n").length;
        leaks.push(`${relative(path)}:${line}: ${match[0].trim()}`);
      }
    }
    expect(leaks).toEqual([]);
  });
});
