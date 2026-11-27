// The sharer's draw overlay (src-tauri/src/screen_share_overlay.rs): a transparent,
// click-through window over the shared monitor. The host hands it stroke batches with
// `window.yappersDraw([...])`; each stroke fades out about three seconds after its last
// point and is forgotten. Nothing is stored and nothing is sent anywhere.
(() => {
  // Keep in step with DRAW_PALETTE in src/features/screenShare/drawModel.ts.
  const PALETTE = ["#ff4d4f", "#40a9ff", "#73d13d", "#ffc53d", "#b37feb", "#ff85c0", "#36cfc9", "#ffffff"];
  const SHOWN_MS = 2400;
  const FADE_MS = 600;
  const SCALE = 65535;

  const root = document.documentElement;
  root.style.background = "transparent";
  document.body.style.margin = "0";
  document.body.style.background = "transparent";
  document.body.style.overflow = "hidden";
  const canvas = document.getElementById("draw");
  canvas.style.position = "fixed";
  canvas.style.inset = "0";
  canvas.style.width = "100vw";
  canvas.style.height = "100vh";
  canvas.style.pointerEvents = "none";
  const context = canvas.getContext("2d");

  /** key -> { color, width, points: number[], updated } */
  const strokes = new Map();
  let frame = 0;

  function fit() {
    const ratio = window.devicePixelRatio || 1;
    canvas.width = Math.round(window.innerWidth * ratio);
    canvas.height = Math.round(window.innerHeight * ratio);
  }

  function draw() {
    frame = 0;
    const now = performance.now();
    context.clearRect(0, 0, canvas.width, canvas.height);
    for (const [key, stroke] of strokes) {
      const age = now - stroke.updated;
      if (age >= SHOWN_MS + FADE_MS) {
        strokes.delete(key);
        continue;
      }
      const points = stroke.points;
      if (points.length < 2) continue;
      context.globalAlpha = age <= SHOWN_MS ? 1 : 1 - (age - SHOWN_MS) / FADE_MS;
      context.strokeStyle = PALETTE[stroke.color] || PALETTE[0];
      context.lineWidth = Math.max(1, (stroke.width / 1000) * canvas.height);
      context.lineCap = "round";
      context.lineJoin = "round";
      context.beginPath();
      context.moveTo((points[0] / SCALE) * canvas.width, (points[1] / SCALE) * canvas.height);
      for (let index = 2; index < points.length; index += 2) {
        context.lineTo((points[index] / SCALE) * canvas.width, (points[index + 1] / SCALE) * canvas.height);
      }
      if (points.length === 2) context.lineTo((points[0] / SCALE) * canvas.width + 0.1, (points[1] / SCALE) * canvas.height);
      context.stroke();
    }
    context.globalAlpha = 1;
    if (strokes.size > 0) frame = requestAnimationFrame(draw);
  }

  window.yappersDraw = (batches) => {
    const now = performance.now();
    for (const batch of batches) {
      const stroke = strokes.get(batch.key) || { color: batch.color, width: batch.width, points: [], updated: now };
      stroke.color = batch.color;
      stroke.width = batch.width;
      stroke.updated = now;
      for (const value of batch.points) stroke.points.push(value);
      strokes.set(batch.key, stroke);
    }
    if (!frame) frame = requestAnimationFrame(draw);
  };

  window.addEventListener("resize", () => {
    fit();
    if (!frame) frame = requestAnimationFrame(draw);
  });
  fit();
})();
