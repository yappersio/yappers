import { Bell, Boxes, Download, History, MessageCircle, Phone, ShieldCheck, Users } from "lucide-react";
import { useEffect, useMemo, useState } from "react";
import { useStore } from "zustand";
import { useShallow } from "zustand/react/shallow";

import { inboxActorPeer, resolveInboxActor } from "../../app/notifications/inboxActor";
import { inboxContextKeys, inboxContexts, pickEntries } from "../../app/notifications/inboxContext";
import { inboxUnread, type InboxItem } from "../../app/notifications/inboxModel";
import { inboxPreferencesStore } from "../../app/notifications/inboxPreferences";
import {
  inboxDefinition,
  inboxKindEnabled,
  inboxTitleParts,
  type InboxCategory,
} from "../../app/notifications/inboxRegistry";
import { inboxRelativeTime } from "../../app/notifications/inboxRowPresentation";
import { inboxStore } from "../../app/notifications/inboxStore";
import { notificationPreferencesStore } from "../../app/notifications/notificationPreferences";
import { useInboxActions } from "../../app/notifications/useInboxActions";
import type { ContactSnapshot } from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import type { Locale } from "../../i18n/locale";
import { HubAvatar } from "../../shared/ui/primitive/HubAvatar";
import { HubBadge } from "../../shared/ui/primitive/HubBadge";
import { HubTooltip } from "../../shared/ui/primitive/HubTooltip";
import { canonicalStore } from "../../state/canonical/canonicalStore";
import { conversationStore, type ConversationEntry } from "../messages/conversationStore";
import { memberNamesFromLists, selectMemberLists } from "../people/personName";
import { scopedSpaceQueryStore, type ScopedQueryEntry } from "../scopedSpaces/scopedSpaceQueryStore";
import { visibleAttachmentName } from "../../shared/files/attachmentSafety";
import { downloadsStore, type DownloadEntry } from "../downloads/downloadsStore";
import { useChatLockState } from "../chatLock/chatLockStore";
import { downloadSourceLine } from "../downloads/downloadText";
import { downloadVisible } from "../downloads/downloadsWindowStore";
import { HomeDownloadIcon, HomeDownloadPreview } from "./HomeDownloadPreview";
import { HomePanel } from "./HomePanel";

/** Rows in Home's recent activity. */
const RECENT_ROWS = 6;

const categoryIcons: Record<InboxCategory, typeof Bell> = {
  security: ShieldCheck, backup: ShieldCheck, files: Download, friends: Users,
  spaces: Boxes, calls: Phone, app: Bell, messages: MessageCircle,
};

const noContacts: readonly ContactSnapshot[] = [];
const noQueries: Record<string, ScopedQueryEntry> = {};
const noConversations: Record<string, ConversationEntry> = {};

/** #222: the finished download an inbox row names, by the id its event key carries (a Space file's
 * origin operation, or a DM file's content id). A large transfer's row names it with the event
 * kind appended. */
export function downloadForInboxItem(
  item: InboxItem,
  entries: readonly DownloadEntry[],
): DownloadEntry | undefined {
  if (item.kind !== "downloadComplete" || item.source.type !== "status") return undefined;
  const prefix = "download:";
  if (!item.source.key.startsWith(prefix)) return undefined;
  const raw = item.source.key.slice(prefix.length);
  const suffix = ":downloadComplete";
  const fileId = raw.endsWith(suffix) ? raw.slice(0, -suffix.length) : raw;
  return entries.find((entry) => entry.file.kind === "space"
    ? entry.file.originOperationId === fileId
    : entry.file.contentId === fileId);
}

/**
 * Home's recent activity (test 0.0.1 #37): the device's newest conversations, calls (a missed one
 * says so), files and other notices, each a row that opens where it happened. Pending friend
 * requests stay with "Needs attention"; the context column keeps the network's deliveries. With
 * nothing yet the panel is not drawn.
 */
export function HomeRecent({ accountId }: { accountId: string }) {
  const { locale, localeTag, messages } = useI18n();
  const items = useStore(inboxStore, (s) => s.document.items);
  const preferences = useStore(inboxPreferencesStore, (s) => s.preferences);
  const showContent = useStore(notificationPreferencesStore, (s) => s.preferences.showContent);
  const contacts = useStore(canonicalStore, (state) => {
    const account = state.loadState.kind === "ready" ? state.loadState.snapshot.account : null;
    return account?.state === "ready" && account.accountId === accountId ? account.contacts : noContacts;
  });
  const locks = useChatLockState();
  const downloads = useStore(downloadsStore, useShallow((state) =>
    state.entries.filter((entry) => entry.accountId === accountId && downloadVisible(entry, locks))));
  const [now, setNow] = useState(Date.now);
  useEffect(() => {
    const timer = window.setInterval(() => setNow(Date.now()), 60_000);
    return () => window.clearInterval(timer);
  }, []);
  const { jump, passwordPrompt } = useInboxActions(accountId, () => undefined);

  const recent = useMemo(() => items
    .filter((item) => inboxKindEnabled(item.kind, preferences) &&
      !(item.kind === "friendRequest" && item.outcome === null))
    .sort((a, b) => b.at - a.at)
    .slice(0, RECENT_ROWS), [items, preferences]);
  // Only the entries the rows' contexts read: the rest of the caches change without Home.
  const keys = useMemo(() => inboxContextKeys(recent, accountId), [recent, accountId]);
  const entries = useStore(scopedSpaceQueryStore, useShallow((state) =>
    state.accountId === accountId ? pickEntries(state.entries, keys.queries) : noQueries));
  const conversations = useStore(conversationStore, useShallow((state) =>
    state.accountId === accountId && showContent ? pickEntries(state.entries, keys.conversations)
      : noConversations));
  const memberLists = useStore(scopedSpaceQueryStore, useShallow((state) =>
    selectMemberLists(state.accountId === accountId ? state.entries : noQueries)));
  const contexts = useMemo(() => inboxContexts(recent, entries, conversations, accountId, showContent),
    [recent, entries, conversations, accountId, showContent]);
  const contactsById = useMemo(() => new Map(contacts.map((contact) => [contact.accountId, contact])),
    [contacts]);
  const members = useMemo(() => memberNamesFromLists(memberLists), [memberLists]);

  if (recent.length === 0) return null;
  const unknownActor = messages.notifications.toast.unknownActor;
  return (
    <HomePanel id="home-recent-title" panel="recent" icon={<History size={16} />}
      title={messages.home.recentTitle}
    >
      <ul data-scope="home-recent" data-part="list"
        className="hub-has-scope hub-scope-home-recent hub-has-part hub-part-list"
      >
        {recent.map((item) => (
          <RecentRow key={item.id} item={item} now={now} locale={locale} localeTag={localeTag}
            actor={resolveInboxActor(item, contactsById, members).name || unknownActor}
            context={contexts.get(item.id) ?? ""} newLabel={messages.home.recentNew}
            download={downloadForInboxItem(item, downloads)}
            onOpen={() => jump(item)}
          />
        ))}
      </ul>
      {passwordPrompt}
    </HomePanel>
  );
}

function RecentRow({ item, actor, context, now, locale, localeTag, newLabel, download, onOpen }: {
  item: InboxItem;
  actor: string;
  context: string;
  now: number;
  locale: Locale;
  localeTag: string;
  newLabel: string;
  /** #222: the finished download this row names, when the session still holds it. */
  download?: DownloadEntry;
  onOpen(): void;
}) {
  const { messages } = useI18n();
  const video = item.source.type === "call" && item.source.video;
  const title = inboxTitleParts(item.kind, locale, actor, item.count, video);
  const peer = inboxActorPeer(item);
  const Icon = categoryIcons[inboxDefinition(item.kind).category];
  const missed = item.kind === "missedCall";
  const time = inboxRelativeTime(item.at, now, locale, localeTag);
  // #222: a finished download reads as its file, not as "download complete"; the file name is in
  // the row and its source line under it. Without this session's entry (a reloaded inbox), the
  // event's context still names the file, and its extension gives the glyph.
  const fallbackName = item.kind === "downloadComplete" && context.trim().length > 0
    ? visibleAttachmentName(context) : null;
  const fileName = download === undefined ? fallbackName : visibleAttachmentName(download.fileName);
  const rowContext = download !== undefined
    ? downloadSourceLine(download.source, messages.downloads)
    : fileName !== null && fileName === context ? "" : context;
  const row = (
    <button type="button" data-scope="home-recent" data-part="row" data-kind={item.kind}
      data-missed={missed ? "" : undefined} onClick={onOpen}
      className="hub-has-scope hub-scope-home-recent hub-has-part hub-part-row"
    >
      <span data-scope="home-recent" data-part="icon" aria-hidden="true"
        className="hub-has-scope hub-scope-home-recent hub-has-part hub-part-icon"
      >
        {download !== undefined || fileName !== null ? (
          <HomeDownloadIcon entry={download} fileName={fileName ?? ""} mediaType={download?.mediaType ?? ""} />
        ) : peer !== undefined ? <HubAvatar seed={peer} name={actor} size="sm" /> : <Icon size={16} />}
        {peer !== undefined && download === undefined && fileName === null && (
          <span data-scope="home-recent" data-part="kind"
            className="hub-has-scope hub-scope-home-recent hub-has-part hub-part-kind"
          >
            <Icon size={10} />
          </span>
        )}
      </span>
      <span data-scope="home-recent" data-part="copy"
        className="hub-has-scope hub-scope-home-recent hub-has-part hub-part-copy"
      >
        <HubTooltip kind="truncation" content={fileName ?? title.text}>
          <span data-scope="home-recent" data-part="title" data-type="body" data-truncate=""
            className="hub-has-scope hub-scope-home-recent hub-has-part hub-part-title"
          >
            {fileName ?? (
              <>
                {title.before}
                {title.actor && <strong data-user-text="">{title.actor}</strong>}
                {title.after}
              </>
            )}
          </span>
        </HubTooltip>
        {rowContext.length > 0 && (
          <span data-scope="home-recent" data-part="context" data-type="caption" dir="auto"
            className="hub-has-scope hub-scope-home-recent hub-has-part hub-part-context"
          >
            {rowContext}
          </span>
        )}
      </span>
      <span data-scope="home-recent" data-part="meta"
        className="hub-has-scope hub-scope-home-recent hub-has-part hub-part-meta"
      >
        <time data-type="meta" dateTime={new Date(item.at).toISOString()}>{time}</time>
        {inboxUnread(item) && <HubBadge kind="label" tone="accent" size="sm" value={newLabel} />}
      </span>
    </button>
  );
  return (
    <li data-scope="home-recent" data-part="item"
      className="hub-has-scope hub-scope-home-recent hub-has-part hub-part-item"
    >
      {download === undefined ? row : (
        <HomeDownloadPreview entry={download} onShowInChat={onOpen}>{row}</HomeDownloadPreview>
      )}
    </li>
  );
}
