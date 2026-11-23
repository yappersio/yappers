# Hub demo kit

Prepared for a later, explicitly requested recording. Creating these scripts
does not launch Hub, connect accounts, access the microphone, or start FFmpeg.
Selectors are verified against the user's Windows release while recording.
The initial rehearsal corrected People filter roles and Relay's inline delivery
metadata. The native window is maximized through its own UI; no synthetic
viewport override is used (a viewport larger than the native client clips it).

## Cast and story

| Person | Theme | Internal experience |
| --- | --- | --- |
| Alice | Relay | relay |
| Bob | Aperture | lens |
| Kevin | Open Sky | sky |

All interface text and chat dialogue are English. Alice creates **The Workshop**
(`#general`, voice `lounge`); Bob creates **After Hours** (`#weekend`, voice
`hangout`). The story includes three friendships, targeted invitations and joins,
different conversations in both Spaces, returning to the original history,
file send/download, and all three participants joining `lounge`.

There is also a real offline catch-up scene: Alice's owned process is stopped
(not hidden to tray, not removed from the Space). Bob and Kevin exchange exactly
10 new English messages and share `offline-checklist.txt`; Kevin downloads it.
Alice restarts on the same data directory and WebView profile. The script waits
for all ten messages and the attachment to appear, then downloads that file on
Alice too. This demonstrates live-peer catch-up; it does not claim offline blob
hosting or mailbox-only file availability. Catch-up may finish before the camera
opens the channel; no artificial loading or arrival animation is inserted.

The owner requested **no voice transmission**. The capture is a silent screen
demo. Voice participation is real, but it is **not proof of audio delivery**.
Push-to-talk is enabled before startup and no transmit key is pressed, avoiding
three microphones feeding back on one computer. Do not add narration, synthetic
speech, a microphone track, or fake speaking indicators.

## Start only after the user says to begin

From `apps/desktop`, using an already built release executable:

```powershell
node e2e/demo/run.mjs launch
```

FFmpeg defaults to the verified `C:/ffmpeg/bin/ffmpeg.exe`; override with
`--ffmpeg C:/another/bin/ffmpeg.exe`. No downloads, package installs, builds,
Vite server, or relay/mailbox provisioning are performed. A configured reachable
operator service is required for friend codes and account networking.

The default executable is this checkout's `target/release/hub-desktop.exe`,
provided by the user as build `8fe39e25`. Override with `--exe` and optionally
`--commit`. The runner records the actual binary's SHA-256 at launch and keeps
the supplied commit separately as **reported**, not independently verified.

The launcher uses the existing runtime harness's process ownership and loopback
CDP checks. It creates three fresh accounts, separate `HUB_DATA_DIR` directories
and WebView2 profiles under a new `hub-desktop-demo-*` temporary directory.
Do not point it at personal data or the old multi-client fixture.

Onboarding and theme selection finish before any recording. Recovery words are
read only to answer the three backup questions, never printed or written to a
fixture. The demo accounts are disposable, not backed up for real use.

At the `demo>` prompt:

- `rehearse`: drive the complete real UI flow without FFmpeg.
- `record`: drive that flow and record separate 1080p H.264 shots, then assemble
  them as `recording/hub-demo.mp4`.
- `stop`: stop only this launch's owned clients. Preserve files and footage.

One take per launch: rehearsal creates real friendships/Spaces, so launch fresh
accounts for filming. There is no reset/delete command and no data restoration
that could make an action appear to happen twice.

The two file-picker steps are explicit operator checkpoints outside recording.
Select `weekend-plan.txt` in Alice's picker and `offline-checklist.txt` in Bob's, then
press Enter in the runner. An automation tool can handle the native picker during the actual
session, or a person can. This avoids pretending a native picker is a browser
file input. The actual send and remote download are recorded and awaited.

## Recording and review

`capture.mjs` uses CDP `Page.startScreencast` and FFmpeg `image2pipe`. Only Hub's
WebView content is captured; no other desktop windows, native file dialogs or
OS audio. Source frames are encoded on a 25 fps timeline (static frames are
held); this is presentation footage, not a latency benchmark.

The full story includes ten offline messages, so allow several minutes; keep
the raw clips for a shorter Discord edit rather than speeding up sync evidence.
Each scene brings its own real client forward. The final movie cuts between
Relay, Aperture and Open Sky at full readable size, rather than squeezing three
whole interfaces into unreadable columns. Raw shots are retained for a shorter
Discord edit. `take.json` records chapter durations and the failed scene, if any.
Only a fully successful take is assembled and marked completed.

The requested readable pace is 90 ms per typed character, an 800 ms hover before
a click, 1.2 s after a click, 1.5 s before a scene and 3 s after its result.
`finish.mjs <absolute-recording-directory>` preserves completed raw footage under
`target/demo-recordings/`, generates English action captions and encodes the
captioned `hub-demo.mp4`. It refuses incomplete takes and existing output folders.

Before publishing, review the whole movie for correct theme/language, actual
receiver-side results, any media error, empty/loading frames, and accidental
personal data. The three clients run on **one machine**: do not label this as a
three-device/WAN benchmark. No fake network status, participants or backend
responses are injected. Permission/reconnect fixes must be in the selected build.

References: [Playwright CDPSession](https://playwright.dev/docs/api/class-cdpsession),
[CDP Page screencast](https://chromedevtools.github.io/devtools-protocol/tot/Page/#method-startScreencast),
[FFmpeg formats](https://ffmpeg.org/ffmpeg-formats.html).

## GIPHY review video

A short silent video for GIPHY's production-key review: the GIF tab with the
"Powered By GIPHY" mark, and a GIF sent and received in a DM and in a Space
channel. Two fresh accounts (Alice and Bob, both on the always-dark Relay
look); friendship, the Space and the Space invite happen before recording.
Stickers are not shown: they are the user's or the Space's own images, not
GIPHY content.

1. Build the release executable with the key in the environment, never on the
   command line or in a file: set `GIPHY_KEY1` in the shell session first
   (`$env:GIPHY_KEY1 = Read-Host`), then run the normal desktop release build.
   `vite.config.ts` reads it at build time. Do not echo it.
2. From `apps/desktop`: `node e2e/demo/run.mjs launch --story giphy --exe <absolute path to that exe>`
   (add `--commit <hash>` to record provenance), then `rehearse` or `record`
   at the `demo>` prompt. A preflight opens the GIF tab before recording and
   aborts with a clear message if it says GIFs are unavailable (a keyless
   build) or shows no results, so such a build is never recorded.
3. `record` writes `<run directory>/recording/hub-demo.mp4` (1080p, no audio).
   Then `node e2e/demo/finish.mjs <absolute recording directory>` adds English
   captions under `target/demo-recordings/` and copies the result to
   `%USERPROFILE%\Downloads\yappers-giphy-review.mp4`.

Receiver-side arrival of each GIF (loaded image, not a queued row) is awaited
on Bob's client before the scene ends. One take per launch, as above.
