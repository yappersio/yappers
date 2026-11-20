// The runner pane (note 33 sections 4 and 8.3, S4): fixed host chrome naming the app and who sent
// it, the recovery-phrase warning, App info and Close, and under it the content box the host's
// native view is placed on. The chrome is DOM in the main window, outside the app's view, so the
// app can never draw over it. The view follows the box on every resize and hides whenever any
// layer, menu or toast of the host would sit under it (DOM cannot draw over a native child).

import { Info, MessageCircle, X } from "lucide-react";
import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { useNavigate } from "react-router";

import { buildConversationRoute, productLocationState } from "../../app/router/routeDescriptors";
import { commandErrorCode } from "../../bridge/commandErrors";
import { webxdcSetBounds, webxdcSetVisible } from "../../bridge/webxdcBridge";
import { commandErrorMessage } from "../../i18n/commandErrors";
import { useI18n } from "../../i18n/I18nProvider";
import { layerStack } from "../../shared/ui/overlay/layerStack";
import { toastStore } from "../../shared/ui/overlay/toast";
import { HubButton, HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubLoading } from "../../shared/ui/primitive/HubLoading";
import { paneLayout, setWebxdcPaneInset, type PaneLayout } from "./paneLayout";
import { viewMayShow, type ViewBox } from "./runnerVisibility";
import { WebxdcAppIcon, webxdcDisplayName } from "./WebxdcCard";
import { closeIfShowing, closeWebxdcRunner, openRunner, viewRect } from "./webxdcRunner";
import {
  openWebxdcInfo,
  retryWebxdcOpen,
  setWebxdcRunnerPhase,
  type WebxdcRunner,
} from "./webxdcStore";

const STAGE = '[data-scope="shell"][data-region="stage"]';
const TOASTS = '[data-scope="toast"][data-part="root"]';

function boxOf(element: Element | null): ViewBox | null {
  if (element === null) return null;
  const rect = element.getBoundingClientRect();
  return { left: rect.left, top: rect.top, right: rect.right, bottom: rect.bottom };
}

/** The pane's place, read again whenever the stage or the window changes size. */
function usePaneLayout(): { layout: PaneLayout; stage: HTMLElement | null } {
  const read = useCallback((): { layout: PaneLayout; stage: HTMLElement | null } => {
    const stage = document.querySelector<HTMLElement>(STAGE);
    return { layout: paneLayout(stage === null ? null : stage.getBoundingClientRect().width, window.innerWidth), stage };
  }, []);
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
  // The stage gives the docked pane its end column; toasts move beside it.
  const { layout, stage } = state;
  useLayoutEffect(() => {
    if (layout.mode !== "docked" || stage === null) return undefined;
    stage.setAttribute("data-webxdc-pane", "");
    stage.style.setProperty("--hub-webxdc-pane-w", `${layout.width}px`);
    setWebxdcPaneInset(layout.width);
    return () => {
      stage.removeAttribute("data-webxdc-pane");
      stage.style.removeProperty("--hub-webxdc-pane-w");
      setWebxdcPaneInset(0);
    };
  }, [layout, stage]);
  return state;
}

export function WebxdcRunnerPane({ runner, accountId, senderName }: {
  runner: WebxdcRunner;
  accountId: string;
  senderName: string;
}) {
  const { messages, locale } = useI18n();
  const text = messages.webxdc;
  const navigate = useNavigate();
  const { layout, stage } = usePaneLayout();
  const view = useRef<HTMLDivElement | null>(null);
  const [box, setBox] = useState<ViewBox | null>(null);
  const opened = useRef<string | null>(null);
  const name = webxdcDisplayName(runner.instance);
  const { instance, phase, attempt } = runner;
  const latest = useRef(runner);
  latest.current = runner;

  // The content box, measured where layout already ran (a resize observation or a window resize).
  useLayoutEffect(() => {
    const element = view.current;
    if (element === null) return undefined;
    let frame = 0;
    const read = () => {
      cancelAnimationFrame(frame);
      frame = requestAnimationFrame(() => setBox((current) => {
        const next = boxOf(element);
        return JSON.stringify(next) === JSON.stringify(current) ? current : next;
      }));
    };
    const observer = new ResizeObserver(read);
    observer.observe(element);
    window.addEventListener("resize", read);
    read();
    return () => {
      cancelAnimationFrame(frame);
      observer.disconnect();
      window.removeEventListener("resize", read);
    };
  }, [layout]);

  // Open once the box is known; a Try again bumps `attempt` and runs it again.
  const measured = box !== null;
  useEffect(() => {
    if (phase !== "opening" || !measured || view.current === null) return undefined;
    const rect = viewRect(view.current.getBoundingClientRect());
    if (rect === null) return undefined;
    let current = true;
    void openRunner(latest.current, rect).then(
      () => {
        // The pane went away while the view was building: take the view down with it.
        if (!current) {
          void closeIfShowing(instance.instance);
          return;
        }
        opened.current = instance.instance;
        setWebxdcRunnerPhase(instance.instance, "open");
      },
      (error: unknown) => {
        if (current) setWebxdcRunnerPhase(instance.instance, "failed", commandErrorCode(error));
      },
    );
    return () => {
      current = false;
    };
    // The runner is read at the start of each attempt; its later changes (a fresh summary) do not reopen.
  }, [instance.instance, phase, attempt, measured]);

  // The native view follows the box.
  useEffect(() => {
    if (phase !== "open" || box === null) return;
    const rect = viewRect({ left: box.left, top: box.top, width: box.right - box.left, height: box.bottom - box.top });
    if (rect !== null) void webxdcSetBounds(rect).catch(() => undefined);
  }, [phase, box]);

  // Hidden under every host layer, and under a tooltip or toast only where it overlaps.
  useEffect(() => {
    if (phase !== "open") return undefined;
    let shown: boolean | null = null;
    let frames: number[] = [];
    const sync = () => {
      const next = viewMayShow({
        view: boxOf(view.current),
        layers: layerStack.layers().map((layer) => ({ kind: layer.kind, box: boxOf(layer.element()) })),
        toasts: [...document.querySelectorAll(TOASTS)].map((toast) => boxOf(toast)!),
      });
      if (next === shown) return;
      shown = next;
      void webxdcSetVisible(next).catch(() => undefined);
    };
    // A floating layer is placed a frame or two after it opens: look again then.
    const schedule = () => {
      sync();
      frames.forEach(cancelAnimationFrame);
      frames = [requestAnimationFrame(() => {
        sync();
        frames.push(requestAnimationFrame(sync));
      })];
    };
    const stopLayers = layerStack.subscribe(schedule);
    const stopToasts = toastStore.subscribe(schedule);
    schedule();
    return () => {
      stopLayers();
      stopToasts();
      frames.forEach(cancelAnimationFrame);
    };
  }, [phase, box]);

  // Leaving the pane (another app replaces it, or the account swaps) closes the view it opened.
  useEffect(() => () => {
    if (opened.current !== null) void closeIfShowing(opened.current);
  }, []);

  const chatLabel = text.paneChat(runner.chat.name);
  const pane = (
    <section data-scope="webxdc-pane" data-part="root" data-mode={layout.mode} data-phase={phase}
      aria-label={text.paneLabel(name)}
      className="hub-has-scope hub-scope-webxdc-pane hub-has-part hub-part-root"
    >
      <header data-scope="webxdc-pane" data-part="chrome" className="hub-has-scope hub-scope-webxdc-pane hub-has-part hub-part-chrome">
        <WebxdcAppIcon />
        <div data-scope="webxdc-pane" data-part="titles" className="hub-has-scope hub-scope-webxdc-pane hub-has-part hub-part-titles">
          <h2 data-scope="webxdc-pane" data-part="name" data-type="label"
            className="hub-has-scope hub-scope-webxdc-pane hub-has-part hub-part-name"
          >
            {name}
          </h2>
          <span data-scope="webxdc-pane" data-part="from" data-type="caption"
            className="hub-has-scope hub-scope-webxdc-pane hub-has-part hub-part-from"
          >
            {text.paneFrom(senderName)}
          </span>
        </div>
        <HubIconButton label={chatLabel} icon={<MessageCircle aria-hidden="true" />} size="sm"
          onClick={() => void navigate(buildConversationRoute(runner.chat.peerAccountId), { state: productLocationState(accountId) })}
        />
        <HubIconButton label={text.paneInfo} icon={<Info aria-hidden="true" />} size="sm"
          onClick={() => openWebxdcInfo(instance.instance, runner.chat)}
        />
        <HubIconButton label={text.paneClose} icon={<X aria-hidden="true" />} size="sm"
          onClick={() => void closeWebxdcRunner()}
        />
      </header>
      <p data-scope="webxdc-pane" data-part="warning" data-type="caption"
        className="hub-has-scope hub-scope-webxdc-pane hub-has-part hub-part-warning"
      >
        {text.paneWarning}
      </p>
      <div ref={view} data-scope="webxdc-pane" data-part="view" className="hub-has-scope hub-scope-webxdc-pane hub-has-part hub-part-view">
        {/* Under the native view; seen only while a host layer hides the app. */}
        {phase === "open" && <WebxdcAppIcon />}
        {phase === "opening" && <HubLoading size="panel" label={text.paneOpening} step={text.paneOpening} />}
        {phase === "failed" && (
          <div data-scope="webxdc-pane" data-part="failed" role="alert"
            className="hub-has-scope hub-scope-webxdc-pane hub-has-part hub-part-failed"
          >
            <WebxdcAppIcon />
            <p data-type="label">{text.paneFailed}</p>
            <p data-type="caption">{commandErrorMessage(locale, runner.errorCode)}</p>
            <HubButton variant="secondary" size="sm" onClick={retryWebxdcOpen}>{text.paneRetry}</HubButton>
          </div>
        )}
      </div>
    </section>
  );
  // Docked, the pane is the stage's own end column (it rounds and clips with the stage's plate).
  return layout.mode === "docked" && stage !== null ? createPortal(pane, stage) : pane;
}
