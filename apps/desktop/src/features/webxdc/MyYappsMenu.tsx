// "My Yapps" sessions (2026-12-06): a popover beside the composer's Yapps button that lists the
// Yapp instances this account is part of across its DMs, groups and Space channels, newest
// activity first. A row opens that Yapp: its chat first (scrolled to the message that carries it),
// then the Yapp itself through the one gated open path the card and a tapped reminder use.

import { useVirtualizer } from "@tanstack/react-virtual";
import { History } from "lucide-react";
import { useRef, useState, type KeyboardEvent } from "react";
import { useNavigate } from "react-router";

import { formatRelativeTime } from "../activity/ActivityItems";
import { readReadyAccount } from "../../app/notifications/readAccount";
import { productLocationState } from "../../app/router/routeDescriptors";
import type { MyYappSession } from "../../bridge/myYappSessionsBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { anatomyProps } from "../../shared/ui/anatomy";
import { HubBadge } from "../../shared/ui/primitive/HubBadge";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubPopover, type HubPopoverContentProps } from "../../shared/ui/primitive/HubPopover";
import { HubSkeleton } from "../../shared/ui/primitive/HubSkeleton";
import { canonicalStore } from "../../state/canonical/canonicalStore";
import { friendName } from "../people/personName";
import { sessionChat, sessionJumpState, sessionWhere } from "./mySessionsModel";
import { useMySessions } from "./useMySessions";
import { webxdcChatRoute } from "./webxdcChatRoute";
import { WebxdcAppIcon } from "./WebxdcCard";
import { requestWebxdcOpenFromReminder, useWebxdcStore } from "./webxdcStore";
import { shownYappName } from "./yappName";
import { bringBackTargetOfSession } from "./yappBringBack";
import { BringBackIconButton, useBringBack } from "./yappBringBackUi";

function scope(part: string) {
  return {
    "data-scope": "webxdc-sessions",
    "data-part": part,
    className: `hub-has-scope hub-scope-webxdc-sessions hub-has-part hub-part-${part}`,
  } as const;
}

const ROW_HEIGHT = 56;
const LIST_MAX_HEIGHT = 336;

export function MyYappsMenu() {
  const { messages } = useI18n();
  const text = messages.webxdc;
  const accountId = useWebxdcStore((state) => state.accountId);
  return (
    <HubPopover label={text.mySessionsTitle} title={text.mySessionsTitle} size="md" disabled={accountId === null}
      closeLabel={messages.common.close}
      trigger={{ render: (props) => (
        <button {...anatomyProps("button", {
...(props),
"className": "hub-icon-button hub-icon-button-md",
"data-scope": "icon-button",
"data-part": "root",
"data-size": "md",
"data-tone": "neutral",
"data-action": "my-yapp-sessions",
"aria-label": text.mySessionsButton
})}>
          <span data-scope="icon-button" data-part="icon" aria-hidden="true"
            className="hub-has-scope hub-scope-icon-button hub-has-part hub-part-icon"><History /></span>
        </button>
      ) }}
      renderContent={(content) => accountId === null ? null : <MyYappsList accountId={accountId} {...content} />}
    />
  );
}

/** A row's secondary action: bring that Yapp back to the bottom of its chat (disabled, with why, where it cannot post). */
function SessionBringBack({ accountId, session, tabIndex }: { accountId: string; session: MyYappSession; tabIndex: number }) {
  const { messages } = useI18n();
  const view = useBringBack(bringBackTargetOfSession(accountId, session));
  if (view === null) return null;
  return (
    <span {...scope("action")}>
      <BringBackIconButton view={view} label={messages.webxdc.bringBack} tabIndex={tabIndex} />
    </span>
  );
}

export function MyYappsList({ accountId, close }: { accountId: string } & HubPopoverContentProps) {
  const { messages, localeTag } = useI18n();
  const text = messages.webxdc;
  const navigate = useNavigate();
  const model = useMySessions(true);
  const scroller = useRef<HTMLDivElement | null>(null);
  const [active, setActive] = useState(0);
  const contacts = readReadyAccount(canonicalStore, accountId)?.contacts ?? [];
  const sessions = model.sessions;
  const friendOf = (session: MyYappSession): string | null => {
    if (session.place.kind !== "dm") return null;
    const peer = session.place.peerAccountId;
    const contact = contacts.find((candidate) => candidate.accountId === peer);
    return contact === undefined ? null : friendName(contact, messages);
  };

  const virtualizer = useVirtualizer({
    count: sessions.length,
    getScrollElement: () => scroller.current,
    estimateSize: () => ROW_HEIGHT,
    overscan: 6,
  });

  function open(session: MyYappSession) {
    if (session.needsNewer) return;
    const chat = sessionChat(session, friendOf(session));
    requestWebxdcOpenFromReminder(session.instance);
    close({ focus: "preserve" });
    void navigate(webxdcChatRoute(chat), { state: { ...productLocationState(accountId), ...sessionJumpState(session) } });
  }

  function focusRow(index: number) {
    const clamped = Math.max(0, Math.min(index, sessions.length - 1));
    setActive(clamped);
    virtualizer.scrollToIndex(clamped);
    requestAnimationFrame(() => {
      scroller.current?.querySelector<HTMLElement>(`[data-row-index="${clamped}"]`)?.focus();
    });
    if (clamped >= sessions.length - 3 && model.hasMore) model.loadMore();
  }

  function onKeyDown(event: KeyboardEvent<HTMLDivElement>) {
    if (event.key === "ArrowDown") { event.preventDefault(); focusRow(active + 1); }
    else if (event.key === "ArrowUp") { event.preventDefault(); focusRow(active - 1); }
    else if (event.key === "Home") { event.preventDefault(); focusRow(0); }
    else if (event.key === "End") { event.preventDefault(); focusRow(sessions.length - 1); }
  }

  if (model.phase === "loading") {
    return (
      <div {...scope("skeleton")} aria-busy="true" aria-label={text.mySessionsLoading}>
        {[0, 1, 2].map((index) => (
          <div key={index} {...scope("skeleton-row")} aria-hidden="true">
            <span {...scope("skeleton-icon")}><HubSkeleton shape="rect" /></span>
            <span {...scope("skeleton-text")}><HubSkeleton shape="line" /><HubSkeleton shape="line" /></span>
          </div>
        ))}
      </div>
    );
  }
  if (model.phase === "error") {
    return (
      <div {...scope("state")}>
        <p data-type="caption" {...scope("empty")}>{text.mySessionsError}</p>
        <HubButton size="sm" onClick={model.retry}>{text.mySessionsRetry}</HubButton>
      </div>
    );
  }
  if (sessions.length === 0) {
    return <p data-type="caption" {...scope("empty")}>{text.mySessionsEmpty}</p>;
  }

  return (
    <div {...scope("list")}>
      <div ref={scroller} {...scope("scroll")} style={{ maxBlockSize: LIST_MAX_HEIGHT }} onKeyDown={onKeyDown}
        onScroll={(event) => {
          const element = event.currentTarget;
          if (model.hasMore && element.scrollHeight - element.scrollTop - element.clientHeight < ROW_HEIGHT * 3) {
            model.loadMore();
          }
        }}
      >
        <ul role="list" {...scope("rows")} style={{ blockSize: virtualizer.getTotalSize() }}>
          {virtualizer.getVirtualItems().map((item) => {
            const session = sessions[item.index]!;
            const where = sessionWhere(session, text, friendOf(session));
            const when = formatRelativeTime(session.lastActivityMs, localeTag);
            const name = shownYappName(session.manifestName);
            return (
              <li key={session.instance} role="listitem" {...scope("item")}
                style={{ position: "absolute", insetBlockStart: 0, insetInlineStart: 0, inlineSize: "100%",
                  blockSize: item.size, transform: `translateY(${item.start}px)` }}
              >
                <button type="button" {...scope("row")} data-row-index={item.index}
                  tabIndex={item.index === active ? 0 : -1}
                  data-unseen={session.hasUnseen ? "true" : undefined}
                  aria-disabled={session.needsNewer ? true : undefined}
                  aria-label={[name, where, text.mySessionsLastActivity(when), session.hasUnseen ? text.mySessionsUnseen : null,
                    session.isHost ? text.mySessionsHost : null].filter(Boolean).join(", ")}
                  onFocus={() => setActive(item.index)}
                  onClick={() => open(session)}
                >
                  <WebxdcAppIcon size="sm"
                    icon={{ kind: "instance", instance: session.instance, iconHash: session.iconHash }}
                  />
                  <span {...scope("text")}>
                    <span data-type="row-title" dir="auto" {...scope("name")}>{name}</span>
                    <span data-type="caption" dir="auto" {...scope("where")}>
                      {session.needsNewer ? text.mySessionsNeedsNewer : where ?? ""}
                    </span>
                  </span>
                  <span {...scope("meta")}>
                    <time data-type="caption" {...scope("when")}
                      dateTime={new Date(session.lastActivityMs).toISOString()}>{when}</time>
                    {session.isHost && <HubBadge kind="label" tone="neutral" emphasis="outline" size="xs" value={text.mySessionsHost} />}
                    {session.hasUnseen && <HubBadge kind="label" tone="accent" size="xs" value={text.mySessionsUnseen} />}
                  </span>
                </button>
                <SessionBringBack accountId={accountId} session={session} tabIndex={item.index === active ? 0 : -1} />
              </li>
            );
          })}
        </ul>
      </div>
      {model.hasMore && (
        <HubButton size="sm" variant="ghost" state={model.loadingMore ? "busy" : "idle"} onClick={model.loadMore}>
          {text.mySessionsMore}
        </HubButton>
      )}
    </div>
  );
}
