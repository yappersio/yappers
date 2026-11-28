import { readdirSync, readFileSync, statSync } from "node:fs";
import { dirname, resolve, relative } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";

const src = resolve(dirname(fileURLToPath(import.meta.url)), "..");
// Leaf art/emoji primitives have no page, panel, row, query or route ownership.
const primitives = new Set([
  "features/composer/EmojiPicker.tsx",
  // Call presentation is shared by phone and desktop, owned by the calls feature.
  "features/calls/CallJoinActions.tsx",
  "features/calls/CallStrip.tsx",
  // A member's role pills are one presentation on every member list, phone and desktop (#145).
  "features/scopedSpaces/RolePills.tsx",
  // A mirrored Space's mark is one leaf on its dock tile and list row, phone and desktop (#171).
  "features/scopedSpaces/SpaceMirrorBadge.tsx",
  // An automated account's BOT badge and a Space's "N bots" are one leaf mark each, on every
  // surface that names a bot, phone and desktop (docs/design/bot-accounts.md).
  "features/people/BotBadge.tsx",
  "features/scopedSpaces/ScopedBotsCount.tsx",
  "features/dock/FolderArt.tsx",
  "features/profile/ProfileBannerArt.tsx",
  // A profile photo that opens larger is one presentation on every profile (#144).
  "features/profile/ProfilePhotoZoom.tsx",
  // The motion benchmark's host renders nothing; both shells lend it their navigation.
  "features/perfDiagnostics/PerfTourHost.tsx",
  // Shared phone and desktop presentations, approved by the owner on 2026-11-16: the Downloads
  // window (a dialog on desktop, a page on the phone) and the sync status rows (the desktop
  // popover and the phone's sheet).
  "features/downloads/DownloadsWindow.tsx",
  "features/sync/SyncStatusBody.tsx",
]);
function files(folder) {
  return readdirSync(folder).flatMap(name => {
    const path = resolve(folder, name);
    return statSync(path).isDirectory() ? files(path) : /\.tsx?$/u.test(path) ? [path] : [];
  });
}
function viewImport(file, specifier) {
  if (!specifier.startsWith(".")) return null;
  const target = resolve(dirname(file), specifier);
  const candidates = /\.tsx?$/u.test(target) ? [target] : [`${target}.ts`, `${target}.tsx`, resolve(target, "index.ts"), resolve(target, "index.tsx")];
  for (const path of candidates) {
    try {
      if (!statSync(path).isFile()) continue;
      const local = relative(src, path).replaceAll("\\", "/");
      return local.startsWith("features/") && path.endsWith(".tsx") && !primitives.has(local) ? local : null;
    } catch { /* Try the next standard module resolution candidate. */ }
  }
  return null;
}
describe("mobile presentation boundary", () => {
  it("does not import desktop feature page, panel or row views", () => {
    const violations = [];
    for (const file of files(resolve(src, "mobile"))) {
      if (file.endsWith(".test.ts") || file.endsWith(".test.tsx")) continue;
      const source = readFileSync(file, "utf8").replace(/\/\*[\s\S]*?\*\/|^\s*\/\/.*$/gmu, "");
      for (const match of source.matchAll(/\b(?:from\s*|import\s*\(\s*|import\s*)(["'])([^"']+)\1/gu)) {
        const view = viewImport(file, match[2]);
        if (view) violations.push(`${relative(src, file).replaceAll("\\", "/")} → ${view}`);
      }
    }
    expect(violations, "Build mobile presentation from shared behavior; do not import a desktop view.").toEqual([]);
  });
});
