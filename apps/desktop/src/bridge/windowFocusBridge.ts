// Window focus bridge (desktop notifications): the main window's native focus, as Tauri reports it
// (`tauri://focus` and `tauri://blur`, behind `core:event:allow-listen`). On Windows Tauri takes it
// from WebView2's GotFocus and LostFocus, so it follows a minimise, Alt+Tab and a click on another
// app, which the page's own visibility does not: WebView2 keeps the page of a minimised window
// "visible" (wry never hides the webview, and the browser flags in `tauri.conf.json` turn off
// Chromium's occlusion tracking). Best effort: in the preview and the tests there is no native
// window, and nothing is heard.

import { getCurrentWindow } from "@tauri-apps/api/window";

/** Calls `onChange` with the window's focus each time it changes, for the app's lifetime. */
export function followWindowFocus(onChange: (focused: boolean) => void): void {
  try {
    void getCurrentWindow()
      .onFocusChanged(({ payload }) => {
        if (typeof payload === "boolean") onChange(payload);
      })
      .catch(() => undefined);
  } catch {
    // No native window (preview, tests): the page's own focus is all there is.
  }
}
