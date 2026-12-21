// The parts of the full Windows suite (.github/workflows/windows-full.yml), as its matrix.
// Usage: node scripts/windows-full-parts.mjs all|PART
import path from "node:path";
import { pathToFileURL } from "node:url";

// hub-app's own tests are most of the suite. libtest takes a test whose path contains a filter,
// and skips one the same way, so the last part holds exactly what the others do not.
const rooms = ["abcdef", "ghijklmnop", "qrstuvwxyz"].map((letters) => [...letters].map((letter) => `scoped_room::${letter}`));

export const parts = [
  ...rooms.map((filters, index) => ({ part: `rooms-${index + 1}`, cargo: "-p hub-app --lib", tests: filters.join(" ") })),
  { part: "app", cargo: "-p hub-app --lib", tests: rooms.flat().map((filter) => `--skip ${filter}`).join(" ") },
  { part: "app-integration", cargo: "-p hub-app --test '*'", tests: "" },
  { part: "desktop", cargo: "-p hub-desktop", tests: "" },
  { part: "store", cargo: "-p hub-store -p hub-mailbox-store", tests: "" },
  { part: "other", cargo: "--workspace --exclude hub-app --exclude hub-desktop --exclude hub-store --exclude hub-mailbox-store", tests: "" },
];

if (process.argv[1] && import.meta.url === pathToFileURL(path.resolve(process.argv[1])).href) {
  const chosen = parts.filter(({ part }) => process.argv[2] === "all" || part === process.argv[2]);
  if (chosen.length === 0) throw new Error(`no part ${process.argv[2]}`);
  console.log(`matrix=${JSON.stringify(chosen)}`);
}
