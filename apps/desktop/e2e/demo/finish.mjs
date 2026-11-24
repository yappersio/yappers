// Finalize a completed take only. Preserve raw scenes and add English action captions.
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { constants } from "node:fs";
import { copyFile, mkdir, readFile, readdir, writeFile } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { cast, ffmpegDefault, giphyReviewFileName } from "./config.mjs";

const source = process.argv[2];
assert.ok(source && path.isAbsolute(source), "Pass the absolute recording directory of a completed take");
const take = JSON.parse(await readFile(path.join(source, "take.json"), "utf8"));
assert.equal(take.completed, true, "Never publish an incomplete take as a finished demo");
const repo = fileURLToPath(new URL("../../../../", import.meta.url));
const destination = path.join(repo, "target", "demo-recordings", path.basename(path.dirname(source)));
await mkdir(path.dirname(destination), { recursive: true });
await mkdir(destination); // Fails if this take was already finalized; never overwrites.
await mkdir(path.join(destination, "raw"));
for (const file of await readdir(source)) {
  if (/^\d{2}-[a-z0-9-]+\.mp4$/.test(file)) {
    await copyFile(path.join(source, file), path.join(destination, "raw", file), constants.COPYFILE_EXCL);
  }
}
await copyFile(path.join(source, "hub-demo.mp4"), path.join(destination, "hub-demo-raw.mp4"), constants.COPYFILE_EXCL);
await copyFile(path.join(source, "take.json"), path.join(destination, "take.json"), constants.COPYFILE_EXCL);

const giphyLabels = {
  "giphy-dm-picker": "Alice opens the GIF tab in a direct message / GIF search powered by GIPHY",
  "giphy-dm-send": "Sending a GIF in a direct message",
  "giphy-dm-bob": "Bob receives the GIF in the direct message",
  "giphy-space-picker": "The GIF tab in a Space channel / powered by GIPHY",
  "giphy-space-send": "Sending a GIF in a Space channel",
  "giphy-space-bob": "Bob receives the GIF in the Space channel",
};

function label(chapter) {
  const { name, person, theme } = chapter;
  if (take.story === "giphy" && giphyLabels[name]) return giphyLabels[name];
  let match;
  if (name.startsWith("intro-")) return `${person} / ${theme}`;
  if ((match = /^friend-request-(\d)-(\d)$/.exec(name))) return `${cast[+match[1]].name} sends ${cast[+match[2]].name} a friend request`;
  if ((match = /^friend-accept-(\d)-(\d)$/.exec(name))) return `${cast[+match[1]].name} accepts ${cast[+match[2]].name}'s request`;
  if (name === "create-workshop") return "Alice creates The Workshop";
  if (name === "create-after-hours") return "Bob creates After Hours";
  if ((match = /^invite-(\d)-(\d)-(general|weekend)$/.exec(name))) return `${cast[+match[1]].name} invites ${cast[+match[2]].name} to ${match[3] === "general" ? "The Workshop" : "After Hours"}`;
  if (name.startsWith("join-")) return `${person} joins ${name.endsWith("general") ? "The Workshop" : "After Hours"}`;
  if (name.startsWith("return-workshop-")) return `${person} switches back to The Workshop`;
  if (name.includes("going-offline")) return "Alice is about to close her app";
  if (name.includes("offline-") && name.startsWith("chat-")) return `Alice is offline / ${person} keeps the conversation going`;
  if (name.includes("caught-up")) return "Alice is back and caught up";
  if (name.startsWith("chat-")) return `${person} / ${name.includes("general") ? "The Workshop" : "After Hours"}`;
  const labels = {
    "share-file": "Alice shares a file in The Workshop",
    "download-file": "Bob downloads the shared file",
    "offline-share-file": "Bob shares a new file while Alice is offline",
    "kevin-downloads-offline-file": "Kevin downloads the new checklist",
    "alice-catches-up": "Alice returns / the missed conversation syncs",
    "alice-downloads-missed-file": "Alice downloads the file shared while she was offline",
  };
  if (labels[name]) return labels[name];
  if (name.startsWith("voice-join-")) return `${person} joins the lounge / microphone transmission off`;
  if (name.startsWith("voice-group-")) return `${person} / ${theme} / three people in the lounge`;
  return `${person} / ${theme}`;
}

function stamp(seconds) {
  const ms = Math.round(seconds * 1000);
  return `${String(Math.floor(ms / 3600000)).padStart(2, "0")}:${String(Math.floor(ms / 60000) % 60).padStart(2, "0")}:${String(Math.floor(ms / 1000) % 60).padStart(2, "0")},${String(ms % 1000).padStart(3, "0")}`;
}
let time = 0;
const cues = take.chapters.map((chapter, index) => {
  assert.ok(Number.isFinite(chapter.seconds) && chapter.seconds > 0, "Missing scene duration");
  const cue = `${index + 1}\n${stamp(time)} --> ${stamp(time + Math.min(chapter.seconds, 4))}\n${label(chapter)}\n`;
  time += chapter.seconds;
  return cue;
});
await writeFile(path.join(destination, "actions.en.srt"), cues.join("\n"), { flag: "wx" });
const child = spawn(ffmpegDefault, ["-hide_banner", "-loglevel", "error", "-n", "-i", "hub-demo-raw.mp4",
  "-vf", "subtitles=actions.en.srt:force_style='FontName=Segoe UI,FontSize=14,Alignment=8,MarginV=12,Outline=2,Shadow=1'",
  "-an", "-c:v", "libx264", "-preset", "fast", "-crf", "20", "-pix_fmt", "yuv420p", "-movflags", "+faststart", "hub-demo.mp4"],
{ cwd: destination, windowsHide: true, stdio: ["ignore", "ignore", "inherit"] });
await new Promise((resolve, reject) => {
  child.once("error", reject);
  child.once("close", code => code === 0 ? resolve() : reject(new Error(`Caption encode failed (${code})`)));
});
const readme = take.story === "giphy"
  ? "Yappers GIPHY review video: English UI; silent video.\nTwo real clients on one Windows machine.\n" +
    "GIF tab with the Powered By GIPHY mark; a GIF sent and received in a DM and in a Space channel.\n" +
    "No synthetic delivery or fake participants.\n" +
    "hub-demo.mp4: action captions. hub-demo-raw.mp4: original assembled footage. raw/: individual scenes.\n"
  : "Hub demo: English UI and messages; silent video.\nThree real clients on one Windows machine.\n" +
    "Includes friendships, two Spaces, file transfer, Alice offline/restart catch-up, and voice-room participation.\n" +
    "No microphone transmission, native-dialog recording, synthetic message delivery or fake participants.\n" +
    "hub-demo.mp4: action captions. hub-demo-raw.mp4: original assembled footage. raw/: individual scenes.\n";
await writeFile(path.join(destination, "README.txt"), readme, { flag: "wx" });
const output = path.join(destination, "hub-demo.mp4");
if (take.story === "giphy") {
  // The owner's hand-off copy; never overwrites an earlier one.
  assert.ok(process.env.USERPROFILE, "USERPROFILE is not set");
  const download = path.join(process.env.USERPROFILE, "Downloads", giphyReviewFileName);
  await copyFile(output, download, constants.COPYFILE_EXCL);
  console.log(`Copied for review: ${download}`);
}
console.log(JSON.stringify({ output, seconds: time }, null, 2));
