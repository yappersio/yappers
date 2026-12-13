import { windowAttention } from "../../../app/notifications/windowAttention";
import { APP_LOCKED_ATTRIBUTE } from "../../../features/lock/lockDom";

// Only a background lock needs this gate. A visible, unfocused window
// must otherwise keep laying out normally (for example on a second screen).
let awaitingFocus = false;

/** The lock keeps the shell mounted at full size. An observer delivery
 * behind that cover says nothing about which panels should be visible. */
export function surfaceCovered(): boolean {
  return awaitingFocus || document.hidden || document.documentElement.hasAttribute(APP_LOCKED_ATTRIBUTE);
}

// The page and native window can return at the same size. One subscription
// serves the shell and all its decor, including retained mobile artwork.
const listeners = new Set<() => void>();
let detach: (() => void) | undefined;

function listen(): () => void {
  const visible = () => {
    // Focus may already have returned when a paused page resumes.
    if (awaitingFocus && windowAttention.attended()) awaitingFocus = false;
    if (surfaceCovered()) return;
    for (const listener of [...listeners]) listener();
  };
  const lock = new MutationObserver((changes) => {
    // A paused WebView can deliver lock and unlock together. Check the
    // mutation records even if the attribute has already been removed.
    if (changes.some((change) => change.attributeName === APP_LOCKED_ATTRIBUTE)) {
      awaitingFocus = true;
    }
    visible();
  });
  lock.observe(document.documentElement, {
    attributes: true,
    attributeFilter: [APP_LOCKED_ATTRIBUTE, "class", "data-hub-material", "hidden"],
  });
  // WebView2 can remain document-visible while minimized.
  const stopAttention = windowAttention.onAttended(visible);
  document.addEventListener("visibilitychange", visible);
  document.addEventListener("resume", visible);
  window.addEventListener("pageshow", visible);
  return () => {
    lock.disconnect();
    stopAttention();
    awaitingFocus = false;
    document.removeEventListener("visibilitychange", visible);
    document.removeEventListener("resume", visible);
    window.removeEventListener("pageshow", visible);
  };
}

export function followSurfaceVisibility(refresh: () => void): () => void {
  if (listeners.size === 0) detach = listen();
  listeners.add(refresh);
  return () => {
    if (!listeners.delete(refresh) || listeners.size) return;
    detach?.();
    detach = undefined;
  };
}

export function hasSurfaceBox(node: HTMLElement): boolean {
  return node.isConnected && node.clientWidth > 0 && node.clientHeight > 0 &&
    getComputedStyle(node).visibility === "visible";
}

/** A size delivery during concealment must not replace a good layout.
 * Reacquire the live targets on the first usable delivery after return.
 * Only the return signal itself can re-arm the root observer. */
export function watchSurfaceLayout(
  root: HTMLElement,
  targets: () => Iterable<Element | null>,
  measure: () => void,
  restorePaint?: () => void,
) {
  let live = true;
  let pendingRestore = false;
  const observed = new Set<Element>();
  const syncTargets = () => {
    const next = new Set<Element>([root]);
    for (const node of targets()) if (node) next.add(node);
    for (const node of observed) if (!next.has(node)) {
      resize.unobserve(node);
      observed.delete(node);
    }
    for (const node of next) if (!observed.has(node)) {
      resize.observe(node);
      observed.add(node);
    }
  };
  const update = () => {
    if (!live || surfaceCovered() || !hasSurfaceBox(root)) return;
    if (pendingRestore) {
      pendingRestore = false;
      syncTargets();
      restorePaint?.();
    }
    measure();
  };
  const resize = new ResizeObserver(update);
  const refresh = () => {
    if (!live) return;
    if (!pendingRestore) syncTargets();
    update();
  };
  const restore = () => {
    if (!live || surfaceCovered()) return;
    pendingRestore = true;
    // Unlock can precede the host's final layout by one delivery. Ask for
    // one fresh observation even if the final size equals the previous one.
    resize.unobserve(root);
    resize.observe(root);
    update();
  };
  const stop = followSurfaceVisibility(restore);
  if (restorePaint) root.addEventListener("contextrestored", restore, true);
  refresh();
  return {
    refresh,
    dispose() {
      live = false;
      stop();
      if (restorePaint) root.removeEventListener("contextrestored", restore, true);
      resize.disconnect();
    },
  };
}

/** Retained phone artwork can change position as the header, call strip or
 * navigation changes, even though the window dimensions remain identical. */
export function followArtworkBox(node: HTMLElement, draw: () => void): () => void {
  const { refresh, dispose } = watchSurfaceLayout(node, () => [], draw);
  const changed = new MutationObserver(refresh);
  if (node.parentElement) changed.observe(node.parentElement, {
    attributes: true, attributeFilter: ["data-shown", "hidden"],
  });
  node.addEventListener("contextrestored", refresh);
  return () => {
    dispose();
    changed.disconnect();
    node.removeEventListener("contextrestored", refresh);
  };
}
