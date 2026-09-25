import { useEffect, useRef, useState, type Ref } from "react";

import {
  getRelaySettings,
  listenForRelayStatus,
  type RelayNotice,
  type RelayStatusEvent,
} from "../../bridge/relaySettingsBridge";
import { relayHost } from "../../features/settings/relaySettingsModel";
import { useI18n } from "../../i18n/I18nProvider";
import type { MessageCatalog } from "../../i18n/types";
import { AlertIcon, CloseIcon, SuccessIcon } from "../../shared/ui/icons/HubIcons";

/** How long a relay notice shows while neither hovered nor focused. */
export const RELAY_TOAST_DURATION_MS = 8_000;

/** One relay notice on screen (plan slice N1). */
export interface RelayToast {
  id: number;
  notice: RelayNotice;
  /** The relay's host, or `null` for a fallback from more than one relay. */
  host: string | null;
}

/**
 * The toast `event` brings, none without a notice. A fallback names the
 * custom relay when there is one (`customUrls`, from the settings); a
 * recovery names the custom relay in use again.
 */
export function relayToastFor(
  event: RelayStatusEvent,
  customUrls: readonly string[] | null,
  id: number,
): RelayToast | null {
  switch (event.notice) {
    case null:
      return null;
    case "fell_back": {
      const [only, ...others] = customUrls ?? [];
      return {
        id,
        notice: "fell_back",
        host: only !== undefined && others.length === 0 ? relayHost(only) : null,
      };
    }
    case "recovered":
      return {
        id,
        notice: "recovered",
        host: event.status.home === null ? null : relayHost(event.status.home),
      };
  }
}

/**
 * Keeps one toast for {@link RELAY_TOAST_DURATION_MS} of time it is not
 * paused (hovered or focused); a newer toast replaces the older and starts
 * the time over, unpaused: the element that was hovered or focused is gone,
 * so the caller reads the pause afresh once the new toast is on screen.
 */
export class RelayToastTimer {
  private readonly onChange: (toast: RelayToast | null) => void;
  private toast: RelayToast | null = null;
  private timer: ReturnType<typeof setTimeout> | null = null;
  private remainingMs = RELAY_TOAST_DURATION_MS;
  private startedAt = 0;
  private paused = false;

  constructor(onChange: (toast: RelayToast | null) => void) {
    this.onChange = onChange;
  }

  show(toast: RelayToast): void {
    this.stop();
    this.toast = toast;
    this.remainingMs = RELAY_TOAST_DURATION_MS;
    this.paused = false;
    this.start();
    this.onChange(toast);
  }

  setPaused(paused: boolean): void {
    if (paused === this.paused) return;
    this.paused = paused;
    if (paused) {
      if (this.timer !== null) {
        this.stop();
        this.remainingMs = Math.max(0, this.remainingMs - (Date.now() - this.startedAt));
      }
    } else if (this.toast !== null) {
      this.start();
    }
  }

  dismiss(): void {
    this.stop();
    this.paused = false;
    if (this.toast === null) return;
    this.toast = null;
    this.onChange(null);
  }

  dispose(): void {
    this.stop();
  }

  private start(): void {
    this.startedAt = Date.now();
    this.timer = setTimeout(() => {
      this.timer = null;
      this.dismiss();
    }, this.remainingMs);
  }

  private stop(): void {
    if (this.timer === null) return;
    clearTimeout(this.timer);
    this.timer = null;
  }
}

/** What a toast says, on screen and to assistive technology. */
export function relayToastMessage(toast: RelayToast, text: MessageCatalog["network"]): string {
  return toast.notice === "fell_back"
    ? text.toastFellBack(toast.host)
    : text.toastRecovered(toast.host ?? "");
}

/** A toast's text for the feedback host's one polite live region. */
export interface RelayAnnouncement {
  id: number;
  text: string;
}

/**
 * The relay fallback and recovery notices (plan slice N1), shown only for an
 * event that carries a notice. The feedback host renders it once, as the top
 * row of its fixed column, so it never covers a feedback ribbon and nothing
 * below it moves; the host's own live region announces it (`onAnnounce`),
 * the host keeping its single polite live channel.
 */
export function RelayStatusToast({
  onAnnounce,
}: {
  onAnnounce(announcement: RelayAnnouncement | null): void;
}) {
  const { messages } = useI18n();
  const [toast, setToast] = useState<RelayToast | null>(null);
  const timerRef = useRef<RelayToastTimer | null>(null);
  const regionRef = useRef<HTMLDivElement>(null);
  const hovered = useRef(false);
  const focused = useRef(false);
  const toastId = toast?.id ?? null;

  useEffect(() => {
    const timer = new RelayToastTimer((next) => {
      if (next === null) {
        hovered.current = false;
        focused.current = false;
      }
      setToast(next);
    });
    timerRef.current = timer;
    let disposed = false;
    let unlisten: (() => void) | null = null;
    let latest = 0;
    listenForRelayStatus((event) => {
      if (event.notice === null) return;
      latest += 1;
      const id = latest;
      // A notice that a newer one overtook while the settings loaded is dropped.
      const settle = (customUrls: readonly string[] | null) => {
        if (disposed || id !== latest) return;
        const next = relayToastFor(event, customUrls, id);
        if (next !== null) timer.show(next);
      };
      if (event.notice === "fell_back") {
        getRelaySettings().then(
          (settings) => settle(settings.urls),
          () => settle(null),
        );
      } else {
        settle(null);
      }
    })
      .then((stop) => {
        if (disposed) stop();
        else unlisten = stop;
      })
      .catch(() => {});
    return () => {
      disposed = true;
      timer.dispose();
      timerRef.current = null;
      unlisten?.();
    };
  }, []);

  function updatePause() {
    timerRef.current?.setPaused(hovered.current || focused.current);
  }

  // A newer toast replaced the element the pointer or focus was on, which
  // reports no leave or blur: read both from the page once it is shown.
  useEffect(() => {
    const region = regionRef.current;
    if (toastId === null || region === null) return;
    hovered.current = region.matches(":hover");
    focused.current = region.contains(document.activeElement);
    timerRef.current?.setPaused(hovered.current || focused.current);
  }, [toastId]);

  const announcement = toast === null ? null : relayToastMessage(toast, messages.network);
  useEffect(() => {
    onAnnounce(
      toastId === null || announcement === null ? null : { id: toastId, text: announcement },
    );
  }, [announcement, onAnnounce, toastId]);

  return (
    <RelayStatusToastView
      regionRef={regionRef}
      toast={toast}
      onDismiss={() => timerRef.current?.dismiss()}
      onHover={(value) => {
        hovered.current = value;
        updatePause();
      }}
      onFocusWithin={(value) => {
        focused.current = value;
        updatePause();
      }}
    />
  );
}

/**
 * The notice region as it renders one toast, or none; see
 * {@link RelayStatusToast}. It carries no live region of its own.
 */
export function RelayStatusToastView({
  regionRef,
  toast,
  onDismiss,
  onHover,
  onFocusWithin,
}: {
  regionRef?: Ref<HTMLDivElement>;
  toast: RelayToast | null;
  onDismiss(): void;
  onHover(hovered: boolean): void;
  onFocusWithin(focused: boolean): void;
}) {
  const { messages } = useI18n();
  const text = messages.network;
  return (
    <div ref={regionRef} className="relay-status-toast-region">
      {toast !== null && (
        <div
          key={toast.id}
          className="relay-status-toast"
          data-notice={toast.notice}
          onMouseEnter={() => onHover(true)}
          onMouseLeave={() => onHover(false)}
          onFocus={() => onFocusWithin(true)}
          onBlur={(event) => {
            if (!event.currentTarget.contains(event.relatedTarget)) onFocusWithin(false);
          }}
        >
          {toast.notice === "fell_back" ? (
            <AlertIcon aria-hidden="true" size={18} />
          ) : (
            <SuccessIcon aria-hidden="true" size={18} />
          )}
          <p>{relayToastMessage(toast, text)}</p>
          <button
            type="button"
            className="icon-button"
            aria-label={text.toastDismiss}
            onClick={onDismiss}
          >
            <CloseIcon aria-hidden="true" size={16} />
          </button>
        </div>
      )}
    </div>
  );
}
