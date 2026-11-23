// Demo-only identities. Never reuse a personal Hub data directory.
import { fileURLToPath } from "node:url";

export const executableDefault = fileURLToPath(new URL("../../../../target/release/hub-desktop.exe", import.meta.url));
export const sourceCommitReported = "8fe39e25"; // User-reported build provenance, not independently attested.
export const cast = [
  { id: "alice", name: "Alice", experience: "relay", theme: "Relay" },
  { id: "bob", name: "Bob", experience: "lens", theme: "Aperture" },
  { id: "kevin", name: "Kevin", experience: "sky", theme: "Open Sky" },
];

export const spaces = [
  { name: "The Workshop", text: "general", voice: "lounge" },
  { name: "After Hours", text: "weekend", voice: "hangout" },
];

export const ffmpegDefault = "C:/ffmpeg/bin/ffmpeg.exe";
export const demoFileName = "weekend-plan.txt";
export const demoFile = "Hub demo — The Workshop\n\nFriday: share ideas.\nSaturday: build something together.\nSunday: meet in the lounge.\n";
export const offlineFileName = "offline-checklist.txt";
export const offlineFile = "Weekend checklist — shared while Alice was offline\n\n10:00 — Meet at the riverside cafe.\nKevin — camera and table booking.\nBob — walking route and backup stop.\nAlice — catch up when you return.\n";
export const viewport = { width: 1440, height: 900 };

export const storyboard = [
  "English UI and dialogue: Alice / Relay, Bob / Aperture, Kevin / Open Sky",
  "Friend requests and acceptance between all three demo accounts",
  "Alice creates The Workshop, invites Bob and Kevin; both join",
  "A real conversation in #general; receiver-side arrival is awaited",
  "Bob creates After Hours and invites Alice and Kevin",
  "Different messages in #weekend; switch back and find #general intact",
  "Choose the demo file outside the recording; record send and remote download",
  "Stop Alice's actual process; Bob and Kevin exchange 10 messages and another file",
  "Restart Alice with the same data directory; await every missed message and download the missed file",
  "Join The Workshop / lounge on all three clients, with push-to-talk enabled",
  "End with the three themes' real voice-room views",
];

// GIPHY review video: two accounts on one always-dark experience.
export const giphyCast = [
  { id: "alice", name: "Alice", experience: "relay", theme: "Relay" },
  { id: "bob", name: "Bob", experience: "relay", theme: "Relay" },
];
export const giphySpace = { name: "The Workshop", text: "general", voice: "lounge" };
export const giphyReviewFileName = "yappers-giphy-review.mp4";
