import { useStore } from "zustand";
import { createStore } from "zustand/vanilla";
import { getConnectionPrivacy, setConnectionPrivacy, type ConnectionPrivacy, type ConnectionPrivacySettings } from "../../bridge/connectionPrivacyBridge";
import { commandErrorCode } from "../../bridge/commandErrors";
import { linkPolicyStore } from "../messageBody/linkPolicyStore";

interface State {
  settings: ConnectionPrivacySettings | null;
  error: string | null;
}

export const connectionPrivacyStore = createStore<State>(() => ({ settings: null, error: null }));
let readNoticeShown = false;
/** One warning per app session, including repeated settings reads. */
export function takePrivacyReadNotice(): boolean {
  if (readNoticeShown || !connectionPrivacyStore.getState().settings?.readFailed) return false;
  readNoticeShown = true;
  return true;
}

let generation = 0;
let loading: Promise<void> | null = null;

function accept(settings: ConnectionPrivacySettings) {
  linkPolicyStore.getState().setPreviewDefault(settings.linkPreviewsDefault);
  connectionPrivacyStore.setState({ settings, error: null });
}

export function loadConnectionPrivacy(): Promise<void> {
  if (loading !== null) return loading;
  const token = ++generation;
  loading = getConnectionPrivacy().then(settings => {
    if (token === generation) accept(settings);
  }).catch(error => {
    if (token === generation) connectionPrivacyStore.setState({ error: commandErrorCode(error) });
  }).finally(() => { loading = null; });
  return loading;
}

export async function saveConnectionPrivacy(choice: ConnectionPrivacy): Promise<void> {
  ++generation;
  if (choice === "private") linkPolicyStore.getState().setPreviewDefault(false);
  try {
    accept(await setConnectionPrivacy(choice));
  } catch (error) {
    // A restart can fail after the choice was saved. Reconcile that durable choice too.
    try { accept(await getConnectionPrivacy()); } catch { /* Keep the last known default. */ }
    throw error;
  }
}

export function useConnectionPrivacy() {
  return useStore(connectionPrivacyStore);
}
