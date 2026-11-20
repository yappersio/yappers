// The page half of the screen share preview (T13): what the webview would give the app, faked. A
// browser tab has no screen to pick, so `getDisplayMedia` answers a canvas stream of a made-up
// desktop, and a stream someone else shares is a short clip of the same desktop, encoded here with
// the page's own `VideoEncoder` (VP8) and played in a loop through the real decode worker. Nothing
// here is the product: `install-preview.mjs` installs it in the preview only.

/** The size of the made-up desktop. */
export const FAKE_DESKTOP = { width: 1280, height: 720 };

const INK = "#e8ecf4";
const DIM = "#8b95a8";

/**
 * Paints the made-up desktop at time `t` (milliseconds): a wallpaper, an editor with a file list,
 * highlighted code that scrolls, a terminal with a progress bar, a chart, and a mouse pointer.
 * `surface` "window" paints just the editor window on the wallpaper. Deterministic in `t`.
 */
export function paintDesktop(ctx, t, surface = "monitor") {
  const { width, height } = FAKE_DESKTOP;
  const wallpaper = ctx.createLinearGradient(0, 0, width, height);
  wallpaper.addColorStop(0, "#1c2b4d");
  wallpaper.addColorStop(1, "#5a3a72");
  ctx.fillStyle = wallpaper;
  ctx.fillRect(0, 0, width, height);
  const inset = surface === "window" ? 70 : 28;
  const x = inset;
  const y = surface === "window" ? 50 : 24;
  const w = width - inset * 2;
  const h = height - y - (surface === "window" ? 50 : 60);

  ctx.fillStyle = "#12151d";
  roundRect(ctx, x, y, w, h, 12);
  ctx.fill();
  ctx.fillStyle = "#1a1f2b";
  roundRect(ctx, x, y, w, 34, 12);
  ctx.fill();
  ctx.fillStyle = "#12151d";
  ctx.fillRect(x, y + 22, w, 12);
  for (const [index, colour] of ["#ff5f57", "#febc2e", "#28c840"].entries()) {
    ctx.fillStyle = colour;
    ctx.beginPath();
    ctx.arc(x + 20 + index * 22, y + 17, 6, 0, Math.PI * 2);
    ctx.fill();
  }
  ctx.font = "600 14px 'Segoe UI', sans-serif";
  ctx.fillStyle = DIM;
  ctx.fillText("hub - screen_share.rs", x + w / 2 - 60, y + 22);

  // File list.
  ctx.fillStyle = "#171b25";
  ctx.fillRect(x, y + 34, 200, h - 34);
  ctx.font = "13px 'Cascadia Mono', Consolas, monospace";
  const files = [
    "src/",
    "  frame.rs",
    "  session.rs",
    "  tree.rs",
    "  notices.rs",
    "tests/",
    "  relay.rs",
  ];
  files.forEach((line, index) => {
    ctx.fillStyle = index === 2 ? INK : DIM;
    ctx.fillText(line, x + 16, y + 64 + index * 22);
  });

  // Code, scrolling one line every second.
  const scroll = Math.floor(t / 1000) % 6;
  const lines = [
    ["fn", "start_stream", "(&mut self) -> Result<()> {"],
    ["  let", "key", "= self.video_key.seal(frame)?;"],
    ["  for", "viewer", "in self.viewers.iter() {"],
    ["    viewer", ".send", "(key.clone()).await?;"],
    ["  }", "", ""],
    ["  self", ".notice", "(Notice::Lowered);"],
    ["  Ok(())", "", ""],
    ["}", "", ""],
    ["", "", ""],
    ["#[test]", "", ""],
    ["fn", "keyframe_on_join", "() {"],
    ["  assert!", "(tree.depth() <= 3)", ";"],
    ["}", "", ""],
  ];
  const codeX = x + 220;
  const codeTop = y + 56;
  for (let row = 0; row < 12; row += 1) {
    const line = lines[(row + scroll) % lines.length];
    let cursor = codeX;
    ctx.fillStyle = DIM;
    ctx.fillText(String(row + 1 + scroll).padStart(2, " "), codeX - 30, codeTop + row * 22);
    for (const [column, part] of line.entries()) {
      if (part === "") continue;
      ctx.fillStyle = ["#7aa2f7", "#e0af68", "#9ece6a"][column % 3];
      ctx.fillText(part, cursor, codeTop + row * 22);
      cursor += ctx.measureText(part).width + 8;
    }
  }
  // A blinking caret.
  if (Math.floor(t / 500) % 2 === 0) {
    ctx.fillStyle = INK;
    ctx.fillRect(codeX + 96, codeTop + 22 * 4 - 13, 2, 17);
  }

  // Terminal.
  const termTop = y + h - 132;
  ctx.fillStyle = "#0c0e14";
  ctx.fillRect(x + 200, termTop, w - 200, 132);
  ctx.fillStyle = "#28c840";
  ctx.fillText("$ cargo test -p hub-app screen_share", x + 220, termTop + 26);
  ctx.fillStyle = INK;
  ctx.fillText("   Compiling hub-app v0.1.0", x + 220, termTop + 48);
  const progress = (t % 6000) / 6000;
  ctx.fillStyle = "#26314a";
  roundRect(ctx, x + 220, termTop + 66, 320, 12, 6);
  ctx.fill();
  ctx.fillStyle = "#7aa2f7";
  roundRect(ctx, x + 220, termTop + 66, Math.max(12, 320 * progress), 12, 6);
  ctx.fill();
  ctx.fillStyle = "#9ece6a";
  ctx.fillText("test result: ok. 41 passed", x + 220, termTop + 106);

  // A small chart on the right of the editor.
  const chartX = x + w - 220;
  ctx.fillStyle = "#171b25";
  roundRect(ctx, chartX, y + 52, 190, 110, 8);
  ctx.fill();
  for (let bar = 0; bar < 8; bar += 1) {
    const value = 0.35 + 0.55 * Math.abs(Math.sin(bar * 1.3 + t / 900));
    ctx.fillStyle = bar % 2 === 0 ? "#7aa2f7" : "#bb9af7";
    ctx.fillRect(chartX + 14 + bar * 21, y + 148 - value * 80, 14, value * 80);
  }

  // The mouse pointer wanders over the editor.
  const px = x + 320 + 140 * Math.sin(t / 1700);
  const py = y + 140 + 70 * Math.cos(t / 1300);
  ctx.fillStyle = "#ffffff";
  ctx.strokeStyle = "#000000";
  ctx.lineWidth = 1;
  ctx.beginPath();
  ctx.moveTo(px, py);
  ctx.lineTo(px, py + 17);
  ctx.lineTo(px + 5, py + 13);
  ctx.lineTo(px + 11, py + 12);
  ctx.closePath();
  ctx.fill();
  ctx.stroke();
}

function roundRect(ctx, x, y, w, h, r) {
  ctx.beginPath();
  ctx.moveTo(x + r, y);
  ctx.arcTo(x + w, y, x + w, y + h, r);
  ctx.arcTo(x + w, y + h, x, y + h, r);
  ctx.arcTo(x, y + h, x, y, r);
  ctx.arcTo(x, y, x + w, y, r);
  ctx.closePath();
}

/** A synthetic camera frame: no preview ever opens a physical camera. */
function paintCamera(ctx, width, height) {
  ctx.fillStyle = "#21464b"; ctx.fillRect(0, 0, width, height);
  ctx.fillStyle = "#6faaa4"; ctx.beginPath(); ctx.ellipse(width / 2, height * .93,
    width * .38, height * .35, 0, 0, Math.PI * 2); ctx.fill();
  ctx.fillStyle = "#dfbca5"; ctx.beginPath(); ctx.ellipse(width / 2, height * .36,
    Math.min(width, height) * .15, Math.min(width, height) * .2, 0, 0, Math.PI * 2); ctx.fill();
}

/**
 * `getDisplayMedia` for a tab with no screen: a stream of the made-up desktop, painted about as
 * often as the request's frame rate, for as long as its track lives. `displaySurface` picks the
 * whole desktop or one window of it.
 */
export function fakeGetDisplayMedia(options = {}) {
  const video = options.video ?? {};
  const requested = video.frameRate?.ideal ?? video.frameRate?.max ?? 30;
  const canvas = document.createElement("canvas");
  const camera = video.displaySurface === "camera";
  canvas.width = camera ? 640 : FAKE_DESKTOP.width;
  canvas.height = camera ? 360 : FAKE_DESKTOP.height;
  const ctx = canvas.getContext("2d");
  const surface = video.displaySurface === "window" ? "window" : "monitor";
  const started = performance.now();
  const paint = () => camera ? paintCamera(ctx, canvas.width, canvas.height) :
    paintDesktop(ctx, performance.now() - started, surface);
  paint();
  const stream = canvas.captureStream(Math.min(30, requested));
  const timer = window.setInterval(paint, 1000 / Math.min(30, requested));
  for (const track of stream.getVideoTracks()) {
    track.addEventListener("ended", () => window.clearInterval(timer));
    const stop = track.stop.bind(track);
    track.stop = () => {
      window.clearInterval(timer);
      stop();
    };
  }
  return Promise.resolve(stream);
}

/** Encodes a short loop of the made-up desktop as VP8, or `null` where the page cannot encode. */
export async function encodeDesktopClip({ frames = 30, fps = 15, source = "screen" } = {}) {
  if (typeof VideoEncoder === "undefined" || typeof VideoFrame === "undefined") return null;
  const width = source === "screen" ? FAKE_DESKTOP.width : source === "portrait" ? 360 : 640;
  const height = source === "screen" ? FAKE_DESKTOP.height : source === "portrait" ? 640 : 360;
  const config = {
    codec: "vp8",
    width,
    height,
    framerate: fps,
    bitrate: 2_500_000,
    latencyMode: "realtime",
  };
  const support = await VideoEncoder.isConfigSupported(config).catch(() => ({ supported: false }));
  if (support.supported !== true) return null;
  const chunks = [];
  const encoder = new VideoEncoder({
    output(chunk) {
      const data = new Uint8Array(chunk.byteLength);
      chunk.copyTo(data);
      chunks.push({ keyframe: chunk.type === "key", data });
    },
    error() {},
  });
  encoder.configure(config);
  const canvas = document.createElement("canvas");
  canvas.width = width;
  canvas.height = height;
  const ctx = canvas.getContext("2d");
  for (let index = 0; index < frames; index += 1) {
    if (source === "screen") paintDesktop(ctx, (index * 1000) / fps + 800);
    else paintCamera(ctx, width, height);
    const frame = new VideoFrame(canvas, { timestamp: Math.round((index * 1_000_000) / fps) });
    encoder.encode(frame, { keyFrame: index === 0 });
    frame.close();
  }
  await encoder.flush();
  encoder.close();
  chunks.width = width; chunks.height = height;
  return chunks.length === 0 ? null : chunks;
}

/**
 * Installs the fakes in this page: `getDisplayMedia`, and `__HUB_SCREEN_SHARE_FEED__`, the frames
 * of a stream someone else shares (`clip()` encodes once, on first use). `permissions` scripts
 * the microphone and camera probe of a call start (#187): `"hold"` leaves it waiting so the
 * asking state is the screenshot, `"denied"` refuses it, and anything else grants it at once.
 */
export function installScreenShareFakes(permissions = {}) {
  const gate = (kind, produce) => {
    const answer = permissions?.[kind] ?? "granted";
    if (answer === "hold") return new Promise(() => {});
    if (answer === "denied") {
      return Promise.reject(new DOMException("Permission denied", "NotAllowedError"));
    }
    return produce();
  };
  if (typeof navigator !== "undefined" && navigator.mediaDevices !== undefined) {
    navigator.mediaDevices.getDisplayMedia = fakeGetDisplayMedia;
    navigator.mediaDevices.getUserMedia = options => options?.audio && !options?.video
      ? gate("microphone", () => Promise.resolve(new MediaStream()))
      : gate("camera", () => fakeGetDisplayMedia({
        video: { ...options.video, displaySurface: "camera" }, audio: false,
      }));
    // A webcam and OBS's virtual camera, named as after the camera was allowed.
    navigator.mediaDevices.enumerateDevices = async () => [
      { kind: "videoinput", deviceId: "preview-webcam", groupId: "", label: "Integrated Webcam" },
      { kind: "videoinput", deviceId: "preview-obs", groupId: "", label: "OBS Virtual Camera" },
    ];
  }
  const clips = new Map();
  window.__HUB_SCREEN_SHARE_FEED__ = {
    clip(source = "screen") {
      if (!clips.has(source)) clips.set(source, encodeDesktopClip({ source }));
      return clips.get(source);
    },
    fps: 15,
  };
}
