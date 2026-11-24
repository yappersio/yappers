// Capture only the attached WebView2 page, never the Windows desktop.
// Real frames, paced at 25 fps. Silence; native dialogs and microphone audio are not captured.
import { spawn } from "node:child_process";
import { writeFile } from "node:fs/promises";
import path from "node:path";
import { setTimeout as delay } from "node:timers/promises";

function childDone(child) {
  return new Promise((resolve, reject) => {
    child.once("error", reject);
    child.once("close", (code) => code === 0 ? resolve() : reject(new Error(`FFmpeg exited with ${code}`)));
  });
}

async function bounded(promise, ms, message) {
  let timer;
  try {
    return await Promise.race([promise, new Promise((_, reject) => {
      timer = setTimeout(() => reject(new Error(message)), ms);
    })]);
  } finally { clearTimeout(timer); }
}

export async function startCapture(page, ffmpeg, output) {
  const cdp = await page.context().newCDPSession(page);
  const initial = await page.screenshot({ type: "jpeg", quality: 85 });
  let latest = initial;
  let stopping = false;
  let captureError = null;
  let frames = 0;
  let stderr = "";
  const child = spawn(ffmpeg, [
    "-hide_banner", "-loglevel", "error", "-n",
    "-f", "image2pipe", "-framerate", "25", "-vcodec", "mjpeg", "-i", "pipe:0",
    "-an", "-vf", "scale=1920:1080:force_original_aspect_ratio=decrease,pad=1920:1080:(ow-iw)/2:(oh-ih)/2:color=0x101114,setsar=1",
    "-c:v", "libx264", "-preset", "veryfast", "-crf", "20", "-pix_fmt", "yuv420p",
    "-movflags", "+faststart", output,
  ], { windowsHide: true, stdio: ["pipe", "ignore", "pipe"] });
  const done = childDone(child);
  void done.catch((error) => { captureError = error; });
  child.stderr.on("data", (data) => { stderr = (stderr + data).slice(-4_000); });
  child.stdin.on("error", (error) => { captureError = error; });
  const onFrame = ({ data, sessionId }) => {
    latest = Buffer.from(data, "base64");
    void cdp.send("Page.screencastFrameAck", { sessionId }).catch((error) => { captureError = error; });
  };
  cdp.on("Page.screencastFrame", onFrame);
  try {
    await cdp.send("Page.startScreencast", {
      format: "jpeg", quality: 85, maxWidth: 1920, maxHeight: 1080, everyNthFrame: 1,
    });
  } catch (error) {
    child.stdin.end();
    child.kill();
    await done.catch(() => {});
    await cdp.detach().catch(() => {});
    throw error;
  }
  const started = performance.now();
  const pump = (async () => {
    while (!stopping) {
      if (captureError) throw captureError;
      const due = started + frames * 40;
      if (performance.now() - due > 2_000) throw new Error("Video encoder fell behind real time");
      await delay(Math.max(0, due - performance.now()));
      if (!child.stdin.write(latest)) {
        await bounded(new Promise((resolve, reject) => {
          const cleanup = () => {
            child.stdin.off("drain", drained);
            child.stdin.off("error", failed);
            child.stdin.off("close", closed);
          };
          const drained = () => { cleanup(); resolve(); };
          const failed = (error) => { cleanup(); reject(error); };
          const closed = () => failed(new Error("Encoder input closed"));
          child.stdin.once("drain", drained);
          child.stdin.once("error", failed);
          child.stdin.once("close", closed);
        }), 5_000, "Encoder input stalled");
      }
      frames++;
    }
  })();
  void pump.catch((error) => { captureError = error; });
  let stopPromise;
  return {
    stop() {
      return stopPromise ??= (async () => {
        stopping = true;
        try {
          await pump;
          await cdp.send("Page.stopScreencast");
          child.stdin.end();
          await bounded(done, 20_000, "FFmpeg finalization timed out");
          if (captureError) throw captureError;
          return { frames, seconds: frames / 25 };
        } catch (error) {
          child.kill();
          throw new Error(`${error.message}${stderr ? `; encoder: ${stderr}` : ""}`);
        } finally {
          cdp.off("Page.screencastFrame", onFrame);
          await cdp.detach().catch(() => {});
          latest = null;
        }
      })();
    },
  };
}

export async function assemble(ffmpeg, directory, clips) {
  // Filenames are generated internally, never user-supplied concat expressions.
  for (const clip of clips) {
    if (!/^\d{2}-[a-z0-9-]+\.mp4$/.test(clip)) throw new Error("Unsafe clip filename");
  }
  const list = path.join(directory, "concat.txt");
  await writeFile(list, clips.map((clip) => `file '${clip}'`).join("\n") + "\n", { flag: "wx" });
  const output = path.join(directory, "hub-demo.mp4");
  const child = spawn(ffmpeg, ["-hide_banner", "-loglevel", "error", "-n", "-f", "concat",
    "-safe", "1", "-i", list, "-c", "copy", "-movflags", "+faststart", output],
  { windowsHide: true, stdio: ["ignore", "ignore", "pipe"] });
  child.stderr.resume();
  try { await bounded(childDone(child), 60_000, "Video assembly timed out"); }
  catch (error) { child.kill(); throw error; }
  return output;
}
