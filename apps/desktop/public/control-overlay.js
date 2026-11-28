// The sharer's control glow (src-tauri/src/screen_share_overlay.rs): a transparent, click-through,
// capture-excluded window over the controlled monitor. The control's look accent/warning token is
// passed as a hex colour; nothing else is shown and nothing is stored.
(() => {
  const root = document.documentElement;
  const glow = document.getElementById("glow");
  window.yappersControl = (state) => {
    const color = typeof state?.color === "string" ? state.color : "#ffc857";
    root.style.setProperty("--control-color", color);
    if (glow !== null) glow.hidden = false;
  };
  // A window the host just built carries its first state from before this script ran.
  if (window.__yappersOverlayState !== undefined) window.yappersControl(window.__yappersOverlayState);
})();
