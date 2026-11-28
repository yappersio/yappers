// The sharer's only clickable control surface (src-tauri/src/screen_share_overlay.rs): a small
// always-on-top window in the controlled monitor's corner. It names the controller and stops the
// grant. It holds no state.
(() => {
  const name = document.getElementById("name");
  const stop = document.getElementById("stop");
  const invoke = window.__TAURI_INTERNALS__?.invoke;
  window.yappersPill = (state) => {
    const who = typeof state?.name === "string" ? state.name : "";
    const color = typeof state?.color === "string" ? state.color : "#ffc857";
    if (name !== null) {
      const label = typeof state?.label === "string" ? state.label : "";
      name.textContent = label === "" ? (who === "" ? "Remote control" : `${who} is controlling`) : label;
    }
    if (stop !== null && typeof state?.stop === "string" && state.stop !== "") {
      stop.textContent = state.stop;
    }
    document.documentElement.style.setProperty("--control-color", color);
  };
  stop?.addEventListener("click", () => {
    if (typeof invoke === "function") {
      void invoke("screen_share_stop_control", {}).catch(() => undefined);
    }
  });
  // A window the host just built carries its first state from before this script ran.
  if (window.__yappersOverlayState !== undefined) window.yappersPill(window.__yappersOverlayState);
})();
