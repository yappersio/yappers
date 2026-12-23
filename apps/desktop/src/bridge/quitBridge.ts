import { invoke } from "@tauri-apps/api/core";

/** Ends the app, as the tray's Quit does. Closing the window only hides it. */
export async function quitApp(): Promise<void> {
  await invoke("quit_app");
}
