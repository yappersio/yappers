import { invoke, isTauri } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { check } from "@tauri-apps/plugin-updater";
import { relaunch } from "@tauri-apps/plugin-process";
import { createStore } from "zustand/vanilla";
import { requestAndroidNative } from "../../shared/platform/androidNative";
import { isAndroidRuntime } from "../../shared/platform/mobileRuntime";
import { isIosRuntime } from "../../shared/platform/iosRuntime";
import { compareVersions, parseAndroidRelease, updateError, type Release, type UpdateError } from "./updateModel";

interface Configuration { version: string; endpoint: string; insecure: boolean; configured: boolean; installRestarts: boolean; previousError: string | null }
type Phase = "idle" | "checking" | "available" | "downloading" | "cancelling" | "installing" | "handoff" | "restart" | "error";
interface UpdateState { current: string; release: Release | null; phase: Phase; open: boolean; downloaded: number; total?: number; error: UpdateError | null; status: "latest" | "cancelled" | null }
export const updateStore = createStore<UpdateState>(() => ({ current: "", release: null, phase: "idle", open: false, downloaded: 0, error: null, status: null }));
let configuration: Configuration | null = null;
let operation = Date.now();
export const playManagesUpdates = () => isAndroidRuntime() && (window as Window & { HubMobile?: { distribution?(): string } }).HubMobile?.distribution?.() === "play";
export const updatesSupported = () => !isIosRuntime() && !playManagesUpdates();
export async function initializeUpdateVersion(): Promise<void> { if (isTauri() && !isIosRuntime()) await config(); }
export async function openPlayStore(): Promise<void> {
  try { await requestAndroidNative("updates.openStore"); }
  catch (error) { updateStore.setState({ error: updateError(error) }); }
}
const busy = () => ["checking", "downloading", "cancelling", "installing"].includes(updateStore.getState().phase);
async function config(): Promise<Configuration> {
  configuration ??= await invoke<Configuration>("update_configuration");
  updateStore.setState({ current: configuration.version });
  return configuration;
}
export async function checkForUpdates(manual = false): Promise<void> {
  if (!updatesSupported() || !isTauri() || busy()) return;
  const previous = updateStore.getState();
  if (previous.phase === "restart") {
    if (manual) updateStore.setState({ open: true });
    return;
  }
  // An automatic check never changes or closes the dialog someone is reading.
  if (!manual && previous.open) return;
  updateStore.setState({ phase: "checking", error: null, status: null });
  try {
    const settings = await config();
    let release: Release | null;
    if (isAndroidRuntime()) {
      const manifest = await requestAndroidNative<unknown>("updates.check", { endpoint: settings.endpoint, insecure: settings.insecure });
      release = parseAndroidRelease(manifest, settings.insecure);
      if (release && compareVersions(release.version, settings.version) <= 0) release = null;
    } else {
      if (!settings.configured) throw { code: "update_configuration" };
      const update = await check({ timeout: 15_000 });
      try { release = update ? { version: update.version, notes: update.body ?? "" } : null; }
      finally { await update?.close(); }
    }
    const phase = release ? previous.phase === "handoff" && previous.release?.version === release.version ? "handoff" : "available" : "idle";
    updateStore.setState({ release, phase, error: settings.previousError ? updateError(settings.previousError) : null, open: release !== null && (manual || previous.release?.version !== release.version), status: release ? null : "latest" });
  } catch (error) {
    // A failed automatic check keeps the release already found, so the next good one does
    // not announce it again.
    if (!manual && previous.release) {
      updateStore.setState(previous);
      return;
    }
    // A check the user asked for shows its own error; an automatic one keeps the failed
    // install the restored app reported.
    const shown = updateError(manual ? error : configuration?.previousError ?? error);
    updateStore.setState({ release: null, phase: "error", error: shown, open: manual });
  }
}
export function dismissUpdate(): void { if (!busy()) updateStore.setState({ open: false }); }
export async function cancelUpdate(): Promise<void> {
  if (updateStore.getState().phase !== "downloading") return;
  const cancelledOperation = operation++;
  updateStore.setState({ phase: "cancelling" });
  try {
    if (isAndroidRuntime()) await requestAndroidNative("updates.cancel", { operation: cancelledOperation });
    else await invoke("cancel_update", { operation: cancelledOperation });
    updateStore.setState({ phase: "available", downloaded: 0, total: undefined, status: "cancelled" });
  } catch (error) { updateStore.setState({ phase: "error", error: updateError(error) }); }
}
export async function downloadUpdate(): Promise<void> {
  const release = updateStore.getState().release;
  if (!release || busy()) return;
  const id = ++operation;
  updateStore.setState({ phase: "downloading", error: null, status: null, downloaded: 0, total: undefined, open: true });
  let unlisten: (() => void) | undefined;
  let poll: ReturnType<typeof setInterval> | undefined;
  try {
    if (isAndroidRuntime()) {
      poll = setInterval(() => { void requestAndroidNative<{ downloaded: number; total?: number }>("updates.progress").then(p => { if (operation === id) updateStore.setState(p); }).catch(() => undefined); }, 250);
      await requestAndroidNative("updates.download", { ...release, operation: id, insecure: configuration?.insecure ?? false });
      if (operation !== id) return;
      updateStore.setState({ phase: "handoff" });
      await openAndroidInstaller();
    } else {
      unlisten = await listen<{ downloaded: number; total?: number }>("hub:update-progress", event => { if (id === operation) updateStore.setState(event.payload); });
      if (id !== operation) return;
      await invoke("download_update", { version: release.version, operation: id });
      if (id !== operation) return;
      updateStore.setState({ phase: "installing" });
      await invoke("install_update");
      if (configuration?.installRestarts) return;
      updateStore.setState({ phase: "restart" });
      await restartUpdate();
    }
  } catch (error) { if (operation === id) updateStore.setState({ phase: "error", error: updateError(error) }); }
  finally { unlisten?.(); if (poll) clearInterval(poll); }
}
export async function openAndroidInstaller(): Promise<void> {
  try { await requestAndroidNative("updates.install"); updateStore.setState({ phase: "handoff", error: null }); }
  catch (error) { updateStore.setState({ phase: "handoff", error: updateError(error) }); }
}
export async function restartUpdate(): Promise<void> {
  try { await relaunch(); }
  catch (error) { updateStore.setState({ phase: "restart", error: updateError(error) }); }
}
