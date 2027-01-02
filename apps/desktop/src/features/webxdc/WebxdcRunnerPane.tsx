// The runner pane (note 33 sections 4 and 8.3, S4): fixed host chrome naming the app and who sent
// it, the recovery-phrase warning, App info and Close, and under it the content box the host's
// native view is placed on. The chrome is DOM in the main window, outside the app's view, so the
// app can never draw over it. The view follows the box on every layout change, a move without a
// resize included, and hides whenever any layer, menu, docked column or toast of the host would
// sit under it (DOM cannot draw over a native child).

import { Fullscreen, Info, Maximize2, MessageCircle, MessageCircleOff, Minimize2, X } from "lucide-react";
import { useCallback, useEffect, useLayoutEffect, useRef, useState, useSyncExternalStore } from "react";
import { createPortal } from "react-dom";
import { useNavigate } from "react-router";

import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { drawerSwipe } from "./mobileYappGestures";
import { productLocationState } from "../../app/router/routeDescriptors";
import { useCollapseNavColumn } from "../../app/shell/RegionSlots";
import { encodeBase64 } from "../../bridge/base64";
import { commandErrorCode } from "../../bridge/commandErrors";
import {
  listenWebxdcImportRequest,
  listenWebxdcInstanceEvent,
  listenWebxdcRealtime,
  listenWebxdcSendRefused,
  listenWebxdcStorageState,
  WEBXDC_UNRESPONSIVE_EVENT,
  webxdcImportAnswer,
  webxdcPlatformStatus,
  webxdcSetBounds,
  webxdcSetVisible,
  type WebxdcImportRequest,
  type WebxdcStorageState,
} from "../../bridge/webxdcBridge";
import { commandErrorMessage } from "../../i18n/commandErrors";
import { WebxdcVideo } from "./WebxdcVideo";
import { useI18n } from "../../i18n/I18nProvider";
import { layerStack } from "../../shared/ui/overlay/layerStack";
import { toast } from "../../shared/ui/overlay/toast";
import { HubBadge } from "../../shared/ui/primitive/HubBadge";
import { HubButton, HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubLoading } from "../../shared/ui/primitive/HubLoading";
import { HubProgress } from "../../shared/ui/primitive/HubProgress";
import { accountStorage } from "../../shared/storage/scopedStorage";
import {
  clampDockedWidth,
  dockedWidthBounds,
  keyedDockedWidth,
  paneLayout,
  readDockedWidth,
  setWebxdcPaneInset,
  writeDockedWidth,
  type PaneLayout,
} from "./paneLayout";
import { viewMayShow, type ViewBox } from "./runnerVisibility";
import { trackViewBox } from "./viewTracker";
import { bringBackTargetOfRunner } from "./yappBringBack";
import { BringBackIconButton, useBringBack } from "./yappBringBackUi";
import { UpdateYappersButton } from "../updates/UpdateYappersButton";
import { WebviewUpdateButton, WebxdcAppIcon, webxdcDisplayName } from "./WebxdcCard";
import { closeIfShowing, closeWebxdcRunner, openRunner, viewRect, type BundleProgress } from "./webxdcRunner";
import {
  handleWebxdcBundleChanged,
  markWebxdcWebviewOutdated,
  minimizeYapp,
  openWebxdcInfo,
  retryWebxdcOpen,
  setWebxdcRunnerPhase,
  type WebxdcRunner,
} from "./webxdcStore";
import { webxdcChatRoute } from "./webxdcChatRoute";
import {
  appRoomHasChat,
  chatLayoutKey,
  chatStripWidth,
  layoutActions,
  readChatShown,
  readYappLayout,
  subscribeAppRoomChat,
  writeChatShown,
  writeYappLayout,
  type YappLayout,
} from "./webxdcLayout";

/** The host's answer to an open on an Android System WebView too old to run mini apps. */
const WEBVIEW_OUTDATED_ERROR = "webxdc_webview_outdated";
/** The host's answer to an open of a Yapp (mode, field or update) a newer Yappers wrote. */
const NEEDS_NEWER_APP_ERROR = "webxdc_needs_newer_app";
const STAGE = '[data-scope="shell"][data-region="stage"]';
const TOASTS = '[data-scope="toast"][data-part="root"]';
const DOCKED_SHEETS = '[data-scope="sheet"][data-presentation="docked"][data-state="open"]';

function boxOf(element: Element | null): ViewBox | null {
  if (element === null) return null;
  const rect = element.getBoundingClientRect();
  return { left: rect.left, top: rect.top, right: rect.right, bottom: rect.bottom };
}

/**
 * The pane's place, read again whenever the stage or the window changes size, in the Yapp's
 * layout (`webxdcLayout`): `chatShown` is whether the chat strip beside a focused Yapp shows.
 */
function usePaneLayout(
  yappLayout: YappLayout,
  chatShown: boolean,
  dockedWidth: number | null,
): { layout: PaneLayout; stage: HTMLElement | null } {
  const read = useCallback((): { layout: PaneLayout; stage: HTMLElement | null } => {
    if (isMobileRuntime()) return { layout: { mode: "sheet" }, stage: null };
    const stage = document.querySelector<HTMLElement>(STAGE);
    const width = stage === null ? null : stage.getBoundingClientRect().width;
    const chat = chatShown && width !== null ? chatStripWidth(width) : 0;
    return { layout: paneLayout(width, window.innerWidth, yappLayout, chat, dockedWidth), stage };
  }, [yappLayout, chatShown, dockedWidth]);
  const [state, setState] = useState(read);
  useLayoutEffect(() => {
    const update = () => setState((current) => {
      const next = read();
      return next.stage === current.stage && JSON.stringify(next.layout) === JSON.stringify(current.layout) ? current : next;
    });
    const observer = new ResizeObserver(update);
    const stage = document.querySelector(STAGE);
    if (stage !== null) observer.observe(stage);
    window.addEventListener("resize", update);
    update();
    return () => {
      observer.disconnect();
      window.removeEventListener("resize", update);
    };
  }, [read]);
  // The stage gives the docked pane its end column, and toasts move beside it. Focused, the pane
  // takes the stage and the route's own content (the chat) narrows to a strip at its end, or
  // hides with the strip.
  const { layout, stage } = state;
  useLayoutEffect(() => {
    if (stage === null) return undefined;
    if (layout.mode === "docked") {
      stage.setAttribute("data-webxdc-pane", "");
      stage.style.setProperty("--hub-webxdc-pane-w", `${layout.width}px`);
      setWebxdcPaneInset(layout.width);
      return () => {
        stage.removeAttribute("data-webxdc-pane");
        stage.style.removeProperty("--hub-webxdc-pane-w");
        setWebxdcPaneInset(0);
      };
    }
    if (layout.mode === "focus") {
      stage.setAttribute("data-webxdc-pane", "focus");
      stage.setAttribute("data-webxdc-chat", layout.chatWidth > 0 ? "shown" : "hidden");
      stage.style.setProperty("--hub-webxdc-chat-w", `${layout.chatWidth}px`);
      return () => {
        stage.removeAttribute("data-webxdc-pane");
        stage.removeAttribute("data-webxdc-chat");
        stage.style.removeProperty("--hub-webxdc-chat-w");
      };
    }
    return undefined;
  }, [layout, stage]);
  return state;
}

// The layout each Yapp entered full screen from, for this run of the app: a Yapp reopened in full
// screen leaves it to where it came from, and one that never had another layout to focus.
const beforeFullLayouts = new Map<string, Exclude<YappLayout, "full">>();

function layoutBeforeFull(instance: string): Exclude<YappLayout, "full"> {
  return beforeFullLayouts.get(instance) ?? "focus";
}

function rememberLayoutBeforeFull(instance: string, layout: Exclude<YappLayout, "full">): void {
  beforeFullLayouts.set(instance, layout);
}

/**
 * The docked pane's start edge (owner bug 2026-12-04: the side panel could not be resized). Drag
 * it, or focus it and use the arrow keys (Shift for bigger steps, Home and End for the bounds);
 * a double click goes back to the default width. The width is kept for every Yapp on this device.
 */
function PaneResizeHandle({ stage, width, label, onWidth }: {
  stage: HTMLElement;
  width: number;
  label: string;
  onWidth(width: number | null): void;
}) {
  const stageWidth = stage.getBoundingClientRect().width;
  const { min, max } = dockedWidthBounds(stageWidth);
  const drag = useRef<{ pointer: number; startX: number; startWidth: number } | null>(null);
  const commit = (next: number | null) => {
    writeDockedWidth(accountStorage, next);
    onWidth(next);
  };
  return (
    <div data-scope="webxdc-pane" data-part="resize" role="separator" aria-orientation="vertical"
      aria-label={label} aria-valuenow={width} aria-valuemin={min} aria-valuemax={max} tabIndex={0}
      className="hub-has-scope hub-scope-webxdc-pane hub-has-part hub-part-resize"
      onPointerDown={(event) => {
        if (event.button !== 0) return;
        event.preventDefault();
        event.currentTarget.setPointerCapture(event.pointerId);
        event.currentTarget.setAttribute("data-dragging", "");
        drag.current = { pointer: event.pointerId, startX: event.clientX, startWidth: width };
      }}
      onPointerMove={(event) => {
        const held = drag.current;
        if (held === null || held.pointer !== event.pointerId) return;
        // The handle is the pane's start edge: toward the start widens it.
        const moved = (event.clientX - held.startX) * (document.documentElement.dir === "rtl" ? 1 : -1);
        onWidth(clampDockedWidth(held.startWidth + moved, stage.getBoundingClientRect().width));
      }}
      onPointerUp={(event) => {
        const held = drag.current;
        if (held === null || held.pointer !== event.pointerId) return;
        drag.current = null;
        event.currentTarget.removeAttribute("data-dragging");
        const moved = (event.clientX - held.startX) * (document.documentElement.dir === "rtl" ? 1 : -1);
        commit(clampDockedWidth(held.startWidth + moved, stage.getBoundingClientRect().width));
      }}
      onPointerCancel={(event) => {
        if (drag.current === null) return;
        drag.current = null;
        event.currentTarget.removeAttribute("data-dragging");
        onWidth(readDockedWidth(accountStorage));
      }}
      onDoubleClick={() => commit(null)}
      onKeyDown={(event) => {
        const next = keyedDockedWidth(
          event.key, width, stage.getBoundingClientRect().width, event.shiftKey, document.documentElement.dir === "rtl",
        );
        if (next === null) return;
        event.preventDefault();
        commit(next);
      }}
    />
  );
}

export function WebxdcRunnerPane({ runner, accountId, senderName, minimized = false }: {
  minimized?: boolean;
  runner: WebxdcRunner;
  accountId: string;
  senderName: string;
}) {
  const { messages, locale } = useI18n();
  const text = messages.webxdc;
  const navigate = useNavigate();
  // The layout the person last left this Yapp in, and whether its chat strip shows (4.8).
  const [yappLayout, setYappLayout] = useState<YappLayout>(() => readYappLayout(runner.instance.instance));
  const chatKey = chatLayoutKey(runner.chat);
  const [chatShown, setChatShown] = useState(() => readChatShown(chatKey));
  const roomHasChat = useSyncExternalStore(subscribeAppRoomChat, () => appRoomHasChat(chatKey), () => false);
  // An app room's chat is its channel's own (#214), and may be off: then there is only the Yapp.
  const hasChat = runner.chat.kind !== "room" || roomHasChat;
  // The docked width the person dragged the pane to (`null`: its default share of the stage).
  const [dockedWidth, setDockedWidth] = useState(() => readDockedWidth(accountStorage));
  const { layout, stage } = usePaneLayout(yappLayout, chatShown && hasChat, dockedWidth);
  const phone = isMobileRuntime();
  const panel = useRef<HTMLElement>(null);
  const swipe = useRef<{ x: number; y: number } | null>(null);
  const wide = layout.mode !== "sheet";
  // The layout full screen was entered from: leaving it goes back there, exactly.
  const [beforeFull, setBeforeFull] = useState(() => layoutBeforeFull(runner.instance.instance));
  const pickLayout = useCallback((next: YappLayout) => {
    if (next === "full" && yappLayout !== "full") {
      setBeforeFull(yappLayout);
      rememberLayoutBeforeFull(runner.instance.instance, yappLayout);
    }
    setYappLayout(next);
    writeYappLayout(runner.instance.instance, next);
  }, [runner.instance.instance, yappLayout]);
  const showChat = useCallback((shown: boolean) => {
    setChatShown(shown);
    writeChatShown(chatKey, shown);
  }, [chatKey]);
  // Focused or full screen, the Space's channel list folds away for the Yapp.
  useCollapseNavColumn(layout.mode === "focus" || layout.mode === "full");
  // Esc leaves full screen, back to the layout it was entered from.
  useEffect(() => {
    if (layout.mode !== "full") return undefined;
    const leave = (event: KeyboardEvent) => {
      if (event.key === "Escape" && !event.defaultPrevented && layerStack.layers().length === 0) {
        pickLayout(beforeFull);
      }
    };
    window.addEventListener("keydown", leave);
    return () => window.removeEventListener("keydown", leave);
  }, [layout.mode, pickLayout, beforeFull]);
  const view = useRef<HTMLDivElement | null>(null);
  const [box, setBox] = useState<ViewBox | null>(null);
  const opened = useRef<string | null>(null);
  const name = webxdcDisplayName(runner.instance);
  const { instance, phase, attempt } = runner;
  const latest = useRef(runner);
  latest.current = runner;

  // Native children cannot follow CSS transforms. Reveal them only at the
  // final drawer bounds. A parked pane needs no animation frame loop.
  useLayoutEffect(() => {
    if (!phone) return trackViewBox(() => boxOf(view.current), setBox);
    setBox(null);
    if (minimized || !panel.current || !view.current) return;
    const node = view.current;
    const measure = () => setBox(boxOf(node));
    const observer = new ResizeObserver(measure);
    const show = () => { measure(); observer.observe(node); };
    const reduced = document.documentElement.dataset.hubMotion === "reduced" ||
      matchMedia("(prefers-reduced-motion: reduce)").matches;
    const animation = reduced ? null : panel.current.animate(
      [{ transform: "translateX(100%)" }, { transform: "translateX(0)" }],
      { duration: 180, easing: "ease-out" },
    );
    if (animation) animation.onfinish = show;
    else show();
    return () => {
      if (animation) { animation.onfinish = null; animation.cancel(); }
      observer.disconnect();
    };
  }, [minimized, phone]);

  // What the engine answered when the view could not start, shown under the error (owner bug
  // 2026-12-04: a failed start said only "not available on this platform").
  const [failureDetail, setFailureDetail] = useState<string | null>(null);

  const [download, setDownload] = useState<BundleProgress | null>(null);
  const downloadLabel = download?.waiting ? messages.scopedSpaces.attachmentWaitingHolder : messages.dmFiles.downloading;
  const opening = useRef<AbortController | null>(null);
  function closePane() {
    opening.current?.abort();
    void closeWebxdcRunner();
  }

  // Open once the box is known; a Try again bumps `attempt` and runs it again.
  const measured = box !== null;
  useEffect(() => {
    if (phase !== "opening" || !measured || view.current === null) return undefined;
    const rect = viewRect(view.current.getBoundingClientRect());
    if (rect === null) return undefined;
    const controller = new AbortController();
    opening.current = controller;
    const { signal } = controller;
    setFailureDetail(null);
    setDownload(null);
    void openRunner(latest.current, rect, signal, (progress) => {
      if (!signal.aborted) setDownload(progress);
    }).then(
      () => {
        // The pane went away while the view was building: take the view down with it.
        if (signal.aborted) {
          void closeIfShowing(instance.instance);
          return;
        }
        opened.current = instance.instance;
        setWebxdcRunnerPhase(instance.instance, "open");
      },
      (error: unknown) => {
        if (signal.aborted) return;
        const code = commandErrorCode(error);
        if (code === "attachment_fetch_cancelled") {
          void closeWebxdcRunner();
          return;
        }
        if (code === WEBVIEW_OUTDATED_ERROR) markWebxdcWebviewOutdated();
        if (code === "webxdc_bundle_changed") {
          void handleWebxdcBundleChanged();
          return;
        }
        setWebxdcRunnerPhase(instance.instance, "failed", code);
        // Read after the phase changed (which ends this attempt's effect): kept while the pane
        // still shows this instance and no new attempt started.
        void webxdcPlatformStatus().then(
          (status) => {
            const now = latest.current;
            if (now.instance.instance === instance.instance && now.phase === "failed") setFailureDetail(status.failureDetail);
          },
          () => undefined,
        );
      },
    );
    return () => {
      controller.abort();
      opening.current = null;
    };
    // The runner is read at the start of each attempt; its later changes (a fresh summary) do not reopen.
  }, [instance.instance, phase, attempt, measured]);

  // The native view follows the box.
  useEffect(() => {
    if (phase !== "open" || box === null || minimized) return;
    const rect = viewRect({ left: box.left, top: box.top, width: box.right - box.left, height: box.bottom - box.top });
    if (rect !== null) void webxdcSetBounds(rect, instance.instance).catch(() => undefined);
  }, [phase, box, minimized, instance.instance]);

  // Hidden under every host layer, and under a tooltip, docked column or toast only where it
  // overlaps. Checked every frame while open: a floating layer is placed a frame or two after it
  // opens, and a docked column animates in, so no single event marks the moment it overlaps.
  const covering = layout.mode === "full" || layout.mode === "sheet";
  useEffect(() => {
    if (phase !== "open") return undefined;
    if (minimized || !measured) {
      void webxdcSetVisible(false, instance.instance).catch(() => undefined);
      return;
    }
    let shown: boolean | null = null;
    let frame = 0;
    const sync = () => {
      const next = viewMayShow({
        view: boxOf(view.current),
        layers: layerStack.layers().map((layer) => ({ kind: layer.kind, box: boxOf(layer.element()) })),
        toasts: [...document.querySelectorAll(TOASTS)].map((toast) => boxOf(toast)!),
        // Full screen covers the docked columns: they sit under the pane, not over the app.
        docked: covering ? [] : [...document.querySelectorAll(DOCKED_SHEETS)].map((sheet) => boxOf(sheet)!),
      });
      if (next !== shown) {
        shown = next;
        void webxdcSetVisible(next, instance.instance).catch(() => undefined);
      }
      frame = requestAnimationFrame(sync);
    };
    sync();
    return () => cancelAnimationFrame(frame);
  }, [phase, covering, minimized, measured, instance.instance]);

  // Note 33, S7: "Live" while the app's realtime channel is joined; a new app starts without it.
  // S7r2: an app room's live session can refuse the join: this device is in a call, or it is full.
  const [live, setLive] = useState(false);
  const [refused, setRefused] = useState<"busy" | "full" | null>(null);
  useEffect(() => {
    setLive(false);
    setRefused(null);
    let stopped = false;
    let unlisten: (() => void) | null = null;
    void listenWebxdcRealtime((change) => {
      if (change.instance !== instance.instance) return;
      setLive(change.live);
      setRefused(change.refused);
    }).then((stop) => {
      if (stopped) stop();
      else unlisten = stop;
    }, () => undefined);
    return () => {
      stopped = true;
      unlisten?.();
    };
  }, [instance.instance]);

  // HUNT-apps-2: an update the host refused to author (past the app's pace, a conflict) is told
  // to the user, once per refusal, never silently dropped.
  useEffect(() => {
    let stopped = false;
    let unlisten: (() => void) | null = null;
    void listenWebxdcSendRefused((refused) => {
      if (refused.instance === instance.instance) {
        toast.show({ tone: "danger", title: commandErrorMessage(locale, refused.code) });
      }
    }).then((stop) => {
      if (stopped) stop();
      else unlisten = stop;
    }, () => undefined);
    return () => {
      stopped = true;
      unlisten?.();
    };
  }, [instance.instance, locale]);

  // The host's watchdog closed a Yapp that stopped responding (a loop, a crash, its renderer
  // gone): the pane says so in one line and offers Reload and Close. The view is already gone.
  useEffect(() => {
    let stopped = false;
    let unlisten: (() => void) | null = null;
    void listenWebxdcInstanceEvent(WEBXDC_UNRESPONSIVE_EVENT, (gone) => {
      if (gone !== instance.instance) return;
      opened.current = null;
      setWebxdcRunnerPhase(instance.instance, "stopped");
    }).then((stop) => {
      if (stopped) stop();
      else unlisten = stop;
    }, () => undefined);
    return () => {
      stopped = true;
      unlisten?.();
    };
  }, [instance.instance]);

  // This device's share of the Yapp: nearly full is told before any change is refused, full
  // once only the Yapp's checkpoint saves.
  const [storageState, setStorageState] = useState<WebxdcStorageState>("open");
  useEffect(() => {
    setStorageState("open");
    let stopped = false;
    let unlisten: (() => void) | null = null;
    void listenWebxdcStorageState((change) => {
      if (change.instance === instance.instance) setStorageState(change.state);
    }).then((stop) => {
      if (stopped) stop();
      else unlisten = stop;
    }, () => undefined);
    return () => {
      stopped = true;
      unlisten?.();
    };
  }, [instance.instance]);

  // A phone's importFiles: the Yapp asks, the person picks with the system file input here.
  const [importRequest, setImportRequest] = useState<WebxdcImportRequest | null>(null);
  const importInput = useRef<HTMLInputElement | null>(null);
  useEffect(() => {
    setImportRequest(null);
    let stopped = false;
    let unlisten: (() => void) | null = null;
    void listenWebxdcImportRequest((request) => {
      if (request.instance === instance.instance) setImportRequest(request);
    }).then((stop) => {
      if (stopped) stop();
      else unlisten = stop;
    }, () => undefined);
    return () => {
      stopped = true;
      unlisten?.();
    };
  }, [instance.instance]);
  const answerImport = useCallback(async (request: WebxdcImportRequest, files: readonly File[]) => {
    setImportRequest(null);
    const total = files.reduce((sum, file) => sum + file.size, 0);
    const fits = files.length <= request.maxFiles && total <= request.maxTotalBytes
      && files.every((file) => file.size <= request.maxFileBytes);
    if (!fits) {
      toast.show({ tone: "warning", title: text.importTooLarge });
      await webxdcImportAnswer(request.instance, request.id, "tooLarge").catch(() => undefined);
      return;
    }
    const picked: { name: string; data: string }[] = [];
    try {
      // One file at a time: only one is held twice, as its bytes and as its text.
      for (const file of files) {
        picked.push({ name: file.name, data: encodeBase64(new Uint8Array(await file.arrayBuffer())) });
      }
      await webxdcImportAnswer(request.instance, request.id, picked);
    } catch {
      // The Yapp's promise rejects instead of waiting; a request already answered ignores this.
      await webxdcImportAnswer(request.instance, request.id, "failed").catch(() => undefined);
    }
  }, [text.importTooLarge]);

  // Leaving the pane (another app replaces it, or the account swaps) closes the view it opened.
  useEffect(() => () => {
    if (opened.current !== null) void closeIfShowing(opened.current);
  }, []);

  const bringBack = useBringBack(bringBackTargetOfRunner(accountId, runner.chat, instance, senderName));
  const chatLabel = text.paneChat(runner.chat.name);
  const actions = layoutActions(yappLayout, beforeFull);
  // Beside the chat, the chat button opens the conversation; focused, full screen or on a phone,
  // it shows or hides the chat beside the Yapp. Full screen, showing it returns to focus.
  const chatToggle = !phone && layout.mode !== "docked" && hasChat;
  const toggleChat = () => {
    if (layout.mode === "full") {
      showChat(true);
      pickLayout("focus");
      return;
    }
    showChat(!chatShown);
  };
  const pane = (
    <section ref={panel} data-minimized={minimized || undefined} data-phone={phone || undefined}
      onPointerDown={(event) => {
        if (!phone || phase !== "open" || !event.isPrimary || (event.target as Element).closest("button,input,a")) return;
        event.currentTarget.setPointerCapture(event.pointerId);
        swipe.current = { x: event.clientX, y: event.clientY };
      }}
      onPointerCancel={() => { swipe.current = null; }}
      onPointerUp={(event) => {
        const start = swipe.current;
        swipe.current = null;
        if (start && drawerSwipe(start, event.clientX, event.clientY) === "close") minimizeYapp();
      }}
      data-scope="webxdc-pane" data-part="root" data-mode={layout.mode} data-phase={phase}
      data-chat={chatToggle && chatShown && layout.mode === "sheet" ? "shown" : undefined}
      aria-label={text.paneLabel(name)}
      className="hub-has-scope hub-scope-webxdc-pane hub-has-part hub-part-root"
    >
      {layout.mode === "docked" && stage !== null && (
        <PaneResizeHandle stage={stage} width={layout.width} label={text.paneResize} onWidth={setDockedWidth} />
      )}
      <header data-scope="webxdc-pane" data-part="chrome" className="hub-has-scope hub-scope-webxdc-pane hub-has-part hub-part-chrome">
        <WebxdcAppIcon icon={phone ? { kind: "instance", instance: instance.instance, iconHash: instance.iconHash } : null} />
        <div data-scope="webxdc-pane" data-part="titles" className="hub-has-scope hub-scope-webxdc-pane hub-has-part hub-part-titles">
          <div data-scope="webxdc-pane" data-part="name-row"
            className="hub-has-scope hub-scope-webxdc-pane hub-has-part hub-part-name-row"
          >
            <h2 data-scope="webxdc-pane" data-part="name" data-type="row-title"
              className="hub-has-scope hub-scope-webxdc-pane hub-has-part hub-part-name"
            >
              {name}
            </h2>
            {phase === "open" && (live || refused !== null) && (
              <span data-scope="webxdc-pane" data-part="live" data-refused={refused ?? undefined}
                className="hub-has-scope hub-scope-webxdc-pane hub-has-part hub-part-live"
              >
                {live ? (
                  <HubBadge kind="label" tone="positive" size="xs" value={text.paneLive} />
                ) : (
                  <HubBadge kind="label" tone="warning" size="xs"
                    value={refused === "full" ? text.paneLiveFull : text.paneLiveBusy}
                  />
                )}
              </span>
            )}
          </div>
          <span data-scope="webxdc-pane" data-part="from" data-type="caption"
            className="hub-has-scope hub-scope-webxdc-pane hub-has-part hub-part-from"
          >
            {text.paneFrom(senderName)}
          </span>
        </div>
        {/* On the phone sheet the header is full of controls; the warning strip below already says "Yapp". */}
        {layout.mode === "full" && (
          <span data-scope="webxdc-pane" data-part="mark"
            className="hub-has-scope hub-scope-webxdc-pane hub-has-part hub-part-mark"
          >
            <HubBadge kind="label" tone="neutral" size="xs" value={text.paneMark} />
          </span>
        )}
        {phone && phase === "open" && (
          <HubIconButton label={text.minimize} icon={<Minimize2 aria-hidden="true" />} size="sm" onClick={minimizeYapp} />
        )}
        {chatToggle ? (
          <HubIconButton
            label={chatShown && layout.mode !== "full" ? text.paneChatHide : text.paneChatShow}
            icon={chatShown && layout.mode !== "full"
              ? <MessageCircleOff aria-hidden="true" />
              : <MessageCircle aria-hidden="true" />}
            size="sm"
            pressed={chatShown && layout.mode !== "full"}
            onClick={toggleChat}
          />
        ) : layout.mode === "docked" ? (
          <HubIconButton label={chatLabel} icon={<MessageCircle aria-hidden="true" />} size="sm"
            onClick={() => void navigate(webxdcChatRoute(runner.chat), { state: productLocationState(accountId) })}
          />
        ) : null}
        {wide && (
          <HubIconButton
            label={actions.focus === "chat" ? text.paneInChat : text.paneFocus}
            icon={actions.focus === "chat" ? <Minimize2 aria-hidden="true" /> : <Maximize2 aria-hidden="true" />}
            size="sm"
            onClick={() => pickLayout(actions.focus)}
          />
        )}
        {wide && (
          <HubIconButton
            label={layout.mode === "full" ? text.paneExitFullScreen : text.paneFullScreen}
            icon={<Fullscreen aria-hidden="true" />}
            size="sm"
            pressed={layout.mode === "full"}
            onClick={() => pickLayout(actions.full)}
          />
        )}
        {bringBack !== null && <BringBackIconButton view={bringBack} label={text.bringBack} />}
        <HubIconButton label={text.paneInfo} icon={<Info aria-hidden="true" />} size="sm"
          onClick={() => openWebxdcInfo(instance.instance, runner.chat, senderName)}
        />
        <HubIconButton label={text.paneClose} icon={<X aria-hidden="true" />} size="sm"
          onClick={closePane}
        />
      </header>
      <p data-scope="webxdc-pane" data-part="warning" data-type="caption"
        className="hub-has-scope hub-scope-webxdc-pane hub-has-part hub-part-warning"
      >
        {text.paneWarning}
      </p>
      {storageState !== "open" && (
        <p data-scope="webxdc-pane" data-part="notice" data-type="caption" role="status"
          className="hub-has-scope hub-scope-webxdc-pane hub-has-part hub-part-notice"
        >
          {storageState === "full" ? text.paneStorageFull : text.paneStorageNearlyFull}
        </p>
      )}
      {importRequest !== null && phase === "open" && (
        <div data-scope="webxdc-pane" data-part="import" role="group" aria-label={text.importTitle(name)}
          className="hub-has-scope hub-scope-webxdc-pane hub-has-part hub-part-import"
        >
          <span data-type="caption" dir="auto">{text.importTitle(name)}</span>
          <HubButton variant="secondary" size="sm"
            onClick={() => void answerImport(importRequest, [])}
          >
            {messages.common.cancel}
          </HubButton>
          <HubButton variant="primary" size="sm" onClick={() => importInput.current?.click()}>
            {text.importChoose}
          </HubButton>
          <input ref={importInput} type="file" hidden tabIndex={-1}
            accept={importRequest.accept.join(",") || undefined} multiple={importRequest.multiple}
            onChange={(event) => {
              const files = Array.from(event.currentTarget.files ?? []);
              event.currentTarget.value = "";
              void answerImport(importRequest, files);
            }}
          />
        </div>
      )}
      {phase === "open" && (
        <WebxdcVideo key={instance.instance} instance={instance.instance} hash={instance.bundleHash} />
      )}
      <div ref={view} data-scope="webxdc-pane" data-part="view" className="hub-has-scope hub-scope-webxdc-pane hub-has-part hub-part-view">
        {/* Under the native view; seen only while a host layer hides the app. */}
        {phase === "open" && <WebxdcAppIcon />}
        {phase === "opening" && (download === null ? (
          <HubLoading size="panel" label={text.paneOpening} step={text.paneOpening} />
        ) : (
          <div data-scope="webxdc-pane" data-part="download"
            className="hub-has-scope hub-scope-webxdc-pane hub-has-part hub-part-download"
          >
            <p data-type="caption" role="status">{downloadLabel}</p>
            <HubProgress label={downloadLabel} value={download.fraction} />
            <HubButton variant="secondary" size="sm" onClick={closePane}>{messages.downloads.cancel}</HubButton>
          </div>
        ))}
        {phase === "stopped" && (
          <div data-scope="webxdc-pane" data-part="stopped" role="alert"
            className="hub-has-scope hub-scope-webxdc-pane hub-has-part hub-part-stopped"
          >
            <p data-type="row-title">{text.paneStopped}</p>
            <HubButton variant="secondary" size="sm" onClick={closePane}>
              {text.paneClose}
            </HubButton>
            <HubButton variant="primary" size="sm" onClick={retryWebxdcOpen}>{text.paneReload}</HubButton>
          </div>
        )}
        {phase === "failed" && (
          <div data-scope="webxdc-pane" data-part="failed" role="alert"
            className="hub-has-scope hub-scope-webxdc-pane hub-has-part hub-part-failed"
          >
            <WebxdcAppIcon />
            <p data-type="row-title">{text.paneFailed}</p>
            <p data-type="caption">{commandErrorMessage(locale, runner.errorCode)}</p>
            {failureDetail !== null && (
              <p data-scope="webxdc-pane" data-part="failed-detail" data-type="caption" dir="auto"
                className="hub-has-scope hub-scope-webxdc-pane hub-has-part hub-part-failed-detail"
              >
                {text.paneFailedDetail(failureDetail)}
              </p>
            )}
            {runner.errorCode === WEBVIEW_OUTDATED_ERROR ? (
              <WebviewUpdateButton />
            ) : runner.errorCode === NEEDS_NEWER_APP_ERROR ? (
              // Forward behaviour: a Yapp a newer Yappers wrote waits for the app update.
              <UpdateYappersButton />
            ) : (
              <HubButton variant="secondary" size="sm" onClick={retryWebxdcOpen}>{text.paneRetry}</HubButton>
            )}
          </div>
        )}
      </div>
    </section>
  );
  // Docked or focused, the pane is a column of the stage (it rounds and clips with the stage's
  // plate); full screen and on a phone it covers the window.
  return (layout.mode === "docked" || layout.mode === "focus") && stage !== null ? createPortal(pane, stage) : pane;
}
