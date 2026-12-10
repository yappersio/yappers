// "Bring back to chat" as the places that offer it draw it: the Yapp message's menu and hover
// actions, the Yapp window's header and a My Yapps row. One hook decides whether it can be pressed
// and why not (the chat's composer is not writable here, or the Yapp was brought back a moment ago)
// and runs it; the entries below only draw that answer.

import { ArrowDownToLine } from "lucide-react";
import { useCallback, useEffect, useState } from "react";
import { useStore } from "zustand";

import { useI18n } from "../../i18n/I18nProvider";
import { toast } from "../../shared/ui/overlay/toast";
import type { HubMenuEntry } from "../../shared/ui/primitive/HubMenu";
import { HubIconButton } from "../../shared/ui/primitive/HubButton";
import type { HubToolbarItem } from "../../shared/ui/primitive/HubToolbar";
import { useCanReply } from "../composer/replyStore";
import { composerPaceLine } from "../scopedSpaces/scopedPacingModel";
import {
  bringBackComposerKey,
  bringBackThrottle,
  bringBackToChat,
  type BringBackTarget,
} from "./yappBringBack";

export interface BringBackView {
  enabled: boolean;
  /** Why it cannot be pressed now, in the reader's words; null when it can. */
  reason: string | null;
  run(): void;
}

/** Re-reads the clock when the guard's minute ends, so a disabled action comes back by itself. */
function useBringBackWaitMs(target: BringBackTarget | null): number {
  const last = useStore(bringBackThrottle.store, (state) =>
    target === null ? undefined : state.last[`${target.accountId}:${target.instance}`]);
  const [now, setNow] = useState(() => Date.now());
  const waitMs = target === null ? 0 : bringBackThrottle.waitMs(target.accountId, target.instance, now);
  useEffect(() => {
    if (last === undefined) return;
    setNow(Date.now());
    const left = bringBackThrottle.waitMs(target?.accountId ?? "", target?.instance ?? "", Date.now());
    if (left <= 0) return;
    const timer = window.setTimeout(() => setNow(Date.now()), left + 50);
    return () => window.clearTimeout(timer);
  }, [last, target?.accountId, target?.instance]);
  return waitMs;
}

/** The action for `target`; null where the place has no Yapp message to answer. */
export function useBringBack(target: BringBackTarget | null): BringBackView | null {
  const { messages, localeTag } = useI18n();
  const text = messages.webxdc;
  const canPost = useCanReply(target === null ? "" : bringBackComposerKey(target));
  const waitMs = useBringBackWaitMs(target);
  const run = useCallback(() => {
    if (target === null) return;
    void bringBackToChat(target, text).then((outcome) => {
      if (outcome.status === "sent") {
        toast.show({ tone: "positive", title: text.bringBackSent, dedupeKey: `yapp-bring:${target.instance}` });
      } else if (outcome.status === "throttled") {
        toast.show({
          tone: "info",
          title: text.bringBackWait(Math.max(1, Math.ceil(outcome.waitMs / 1000))),
          dedupeKey: `yapp-bring:${target.instance}`,
        });
      } else {
        toast.show({
          tone: "info",
          title: composerPaceLine(outcome.wait, localeTag, messages.scopedSpaces),
          dedupeKey: `yapp-bring:${target.instance}`,
        });
      }
    });
  }, [localeTag, messages.scopedSpaces, target, text]);
  if (target === null) return null;
  const reason = !canPost
    ? text.bringBackNoPost
    : waitMs > 0
      ? text.bringBackWait(Math.max(1, Math.ceil(waitMs / 1000)))
      : null;
  return { enabled: reason === null, reason, run };
}

/** The message menu's entry. */
export function bringBackMenuEntry(view: BringBackView | null, label: string): HubMenuEntry | null {
  if (view === null) return null;
  return {
    id: "bring-back",
    label,
    icon: <ArrowDownToLine aria-hidden="true" />,
    disabled: !view.enabled,
    ...(view.reason === null ? {} : { description: view.reason }),
    onSelect: view.run,
  };
}

/** The accessible name: the reason joins the label while the action is disabled, so the tooltip says why. */
export function bringBackLabel(view: BringBackView, label: string): string {
  return view.reason === null ? label : `${label}. ${view.reason}`;
}

/** A hover toolbar's item. */
export function bringBackToolbarItem(view: BringBackView | null, label: string): HubToolbarItem | null {
  if (view === null) return null;
  return {
    id: "bring-back",
    content: <BringBackIconButton view={view} label={label} />,
  };
}

/** The icon button of the Yapp window's header and the hover toolbar. */
export function BringBackIconButton({ view, label, tabIndex }: { view: BringBackView; label: string; tabIndex?: number }) {
  return (
    <HubIconButton
      label={bringBackLabel(view, label)}
      size="sm"
      icon={<ArrowDownToLine aria-hidden="true" />}
      disabled={!view.enabled}
      data-action="bring-back"
      {...(tabIndex === undefined ? {} : { tabIndex })}
      onClick={view.run}
    />
  );
}
