import { MessagesSquare } from "lucide-react";
import { createContext, useContext, useMemo, type ReactNode } from "react";

import type { ScopedSidebarThreads } from "../../../bridge/scopedThreadDto";
import { useI18n } from "../../../i18n/I18nProvider";
import { anatomyProps } from "../../../shared/ui/anatomy";
import { ScopedUnreadCount } from "../ScopedUnreadCount";

import { useThreadActions } from "./ThreadActionsContext";
import { sidebarThreadsByChannel } from "./threadModel";
import { useSidebarThreads } from "./useScopedThreadData";

export const SidebarThreadsContext = createContext<ReadonlyMap<string, ScopedSidebarThreads> | null>(null);

/**
 * Reads the Space's sidebar thread rows once for the whole scene and hands them to the channel
 * rows (`SidebarThreadRows`) and the channel header's unread dot below. Where the scene offers no threads it reads nothing.
 */
export function SidebarThreadsProvider({ spaceId, children }: { spaceId: string; children: ReactNode }) {
  const actions = useThreadActions();
  const { state } = useSidebarThreads(spaceId, actions !== null);
  const data = state.status === "ready" ? state.data : state.status === "error" ? state.data : null;
  const byChannel = useMemo(() => (data === null ? null : sidebarThreadsByChannel(data)), [data]);
  return <SidebarThreadsContext.Provider value={byChannel}>{children}</SidebarThreadsContext.Provider>;
}

/** Whether a thread the reader follows in `channelId` has unread messages (the header's dot). */
export function useFollowedThreadUnread(channelId: string): boolean {
  const row = useContext(SidebarThreadsContext)?.get(channelId);
  return row?.threads.some((thread) => thread.following && thread.unread > 0) ?? false;
}

/**
 * A channel's nested thread rows under its own row (a thread's title and its unread count, as
 * Discord lists them), then "N more threads" when the channel has more than the list shows, which
 * opens that channel's Threads list. A channel with no threads draws nothing at all, so its row
 * and the rows around it keep their heights.
 */
export function SidebarThreadRows({ channelId }: { channelId: string }) {
  const { messages } = useI18n();
  const text = messages.threads;
  const actions = useThreadActions();
  const row = useContext(SidebarThreadsContext)?.get(channelId);
  if (actions === null || row === undefined || (row.threads.length === 0 && row.more === 0)) return null;
  return (
    <>
      {row.threads.map((thread) => (
        <li
          key={thread.anchor}
          data-unread={thread.unread > 0 ? "" : undefined}
          data-archived={thread.archived ? "" : undefined}
          {...anatomyProps("li", { "data-scope": "channel-thread-row", "data-part": "root" })}
        >
          <button
            type="button"
            aria-label={text.sidebarThreadLabel(thread.title)}
            {...anatomyProps("button", { "data-scope": "channel-thread-row", "data-part": "link" })}
            onClick={() => actions.openThread({ channelId, anchor: thread.anchor, summary: thread })}
          >
            <MessagesSquare
              aria-hidden="true"
              size={14}
              {...anatomyProps("svg", { "data-scope": "channel-thread-row", "data-part": "icon" })}
            />
            <span
              data-user-text=""
              data-truncate=""
              data-type="nav-item"
              {...anatomyProps("span", { "data-scope": "channel-thread-row", "data-part": "name" })}
            >
              {thread.title}
            </span>
            {thread.unread > 0 && (
              <span {...anatomyProps("span", { "data-scope": "channel-thread-row", "data-part": "end" })}>
                <ScopedUnreadCount count={thread.unread} describe={messages.scopedSpaces.unreadCount} />
              </span>
            )}
          </button>
        </li>
      ))}
      {row.more > 0 && (
        <li {...anatomyProps("li", { "data-scope": "channel-thread-row", "data-part": "more-root" })}>
          <button
            type="button"
            data-type="caption"
            {...anatomyProps("button", { "data-scope": "channel-thread-row", "data-part": "more" })}
            onClick={() => actions.openThreadList(channelId)}
          >
            {text.sidebarMoreThreads(row.more)}
          </button>
        </li>
      )}
    </>
  );
}
