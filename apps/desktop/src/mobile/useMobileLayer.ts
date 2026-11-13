import { useLayoutEffect, useRef } from "react";
import { isMobileRuntime } from "../shared/platform/mobileRuntime";

type Entry = { id: number; close: () => boolean | void; active: boolean; committed: boolean; kind: "layer" | "route" };
const entries: Entry[] = [];
let nextId = 0;
let installed = false;
let popping = false;
let pendingBack = false;
const KEY = "hubMobileLayer";

// The five bottom-navigation roots, as MobileShell's `tabRoot` names them; Activity is a pushed
// page.
export const mobileTabPaths: ReadonlySet<string> = new Set(["/home", "/people", "/messages", "/messages/classic", "/spaces", "/settings"]);

function publish() {
  document.documentElement.dataset.mobileHistoryDepth = String(entries.filter((entry) => entry.active).length);
}

function install() {
  if (installed) return;
  installed = true;
  window.addEventListener("popstate", (event: PopStateEvent) => {
    const destination = Number(event.state?.[KEY] ?? 0);
    const removed = entries.filter((entry) => entry.committed && entry.id > destination);
    for (const entry of removed.reverse()) {
      entries.splice(entries.indexOf(entry), 1);
      if (entry.active) {
        entry.active = false;
        popping = true;
        const dismissed = entry.close();
        popping = false;
        if (dismissed === false) {
          entry.id = ++nextId;
          entry.active = true;
          entries.push(entry);
          commit(entry);
        }
      }
    }
    publish();
    // A layer beneath another layer can be closed by a route change. Skip its obsolete entry.
    const current = entries.find((entry) => entry.id === destination);
    if (current && !current.active) { pendingBack = true; window.history.back(); return; }
    pendingBack = false;
    for (const entry of entries.filter((candidate) => candidate.active && !candidate.committed)) commit(entry);
  });
  window.addEventListener("hub:android-back", () => {
    if (entries.some((entry) => entry.active)) window.history.back();
  });
}

function commit(entry: Entry) {
  entry.committed = true;
  window.history.pushState({ ...window.history.state, [KEY]: entry.id }, "");
}

function push(close: () => boolean | void, kind: Entry["kind"] = "layer"): Entry {
  install();
  const entry = { id: ++nextId, close, active: true, committed: false, kind };
  entries.push(entry);
  // Keep session callbacks bounded even when the user switches routes for a long time.
  while (entries.length > 32) entries.shift()!.active = false;
  if (!pendingBack) commit(entry);
  publish();
  return entry;
}

/** Browser history is the Android dismissal order; no product data enters the URL. */
export function useMobileLayer(open: boolean, onClose: () => boolean | void): void {
  const close = useRef(onClose);
  close.current = onClose;
  useLayoutEffect(() => {
    if (!open || !isMobileRuntime()) return;
    const entry = push(() => close.current());
    return () => {
      if (!entry.active) return;
      entry.active = false;
      publish();
      if (!popping && entry.committed && window.history.state?.[KEY] === entry.id) {
        pendingBack = true;
        window.history.back();
      }
    };
  }, [open]);
}

/** The existing product router owns routes. History stores only a callback to its prior route. */
export function useMobileRouteHistory(pathname: string, restore: (path: string) => void): void {
  const previous = useRef(pathname);
  const restoring = useRef(false);
  const callback = useRef(restore);
  callback.current = restore;
  useLayoutEffect(() => {
    if (!isMobileRuntime() || previous.current === pathname) return;
    const before = previous.current;
    previous.current = pathname;
    if (restoring.current) {
      restoring.current = false;
      return;
    }
    // Switching top-level tabs starts a destination, rather than adding an endless Back chain.
    if (mobileTabPaths.has(pathname)) {
      for (const entry of entries.filter(item => item.kind === "route")) {
        entry.active = false;
        entries.splice(entries.indexOf(entry), 1);
      }
      publish();
      return;
    }
    push(() => {
      restoring.current = true;
      window.dispatchEvent(new Event("hub:mobile-pop"));
      callback.current(before);
    }, "route");
    for (const entry of entries.filter(item => item.kind === "route").slice(0, -16)) {
      entry.active = false;
      entries.splice(entries.indexOf(entry), 1);
    }
    publish();
  }, [pathname]);
  const mounted = useRef(false);
  useLayoutEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
      queueMicrotask(() => {
        if (mounted.current) return; // React StrictMode's rehearsal keeps the live owner.
        for (const entry of entries) entry.active = false;
        entries.splice(0);
        publish();
      });
    };
  }, []);
}
