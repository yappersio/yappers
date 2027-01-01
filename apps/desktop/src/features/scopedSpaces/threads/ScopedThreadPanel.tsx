import { ArrowLeft, Maximize2, MoreHorizontal } from "lucide-react";
import { useCallback, useRef, useState, type ReactNode, type RefObject } from "react";

import type { ContactSnapshot } from "../../../bridge/backend";
import type { ScopedRoleSummary } from "../../../bridge/scopedRolesBridge";
import type { ScopedChannelSummary, ScopedSpaceMember } from "../../../bridge/scopedSpacesBridge";
import { SCOPED_THREAD_AUTO_ARCHIVE_CHOICES, type ScopedThreadSummary } from "../../../bridge/scopedThreadDto";
import {
  scopedSetThreadFollowing,
  scopedSetThreadHiddenForMe,
  scopedUpdateThread,
  type ScopedThreadUpdate,
} from "../../../bridge/scopedThreadsBridge";
import { commandErrorCode } from "../../../bridge/scopedValidation";
import { useI18n } from "../../../i18n/I18nProvider";
import { isMobileRuntime } from "../../../shared/platform/mobileRuntime";
import { anatomyProps } from "../../../shared/ui/anatomy";
import { CloseIcon } from "../../../shared/ui/icons/HubIcons";
import { useConfirm } from "../../../shared/ui/overlay/useConfirm";
import { toast } from "../../../shared/ui/overlay/toast";
import { HubButton, HubIconButton } from "../../../shared/ui/primitive/HubButton";
import { HubEmptyState } from "../../../shared/ui/primitive/HubEmptyState";
import { HubMenu } from "../../../shared/ui/primitive/HubMenu";
import type { HubMenuEntry } from "../../../shared/ui/primitive/menuModel";

import { ScopedThreadChat } from "./ScopedThreadChat";
import { ScopedThreadNameDialog } from "./ScopedThreadNameDialog";
import { threadAbilities, threadMenuAsksFirst, threadMenuPlan } from "./threadModel";
import { useChannelThreads } from "./useScopedThreadData";

export interface ScopedThreadPanelProps {
  accountId: string;
  spaceId: string;
  channel: ScopedChannelSummary;
  channels: readonly ScopedChannelSummary[];
  /** The thread's anchor: the id its messages name. */
  anchor: string;
  /** What the opener already knew of the thread, shown until the list answers. */
  initial?: ScopedThreadSummary;
  /** The reader started the thread just now: the list may not hold its row yet. */
  created?: boolean;
  localName: string | null;
  contacts: readonly ContactSnapshot[];
  ownerAccountId: string | null;
  members: readonly ScopedSpaceMember[] | null;
  roles: readonly ScopedRoleSummary[] | null;
  canDeleteOthers: boolean;
  canReact: boolean;
  canAttachFiles: boolean;
  /** The reader holds `send_in_threads` in the channel. */
  canSendInThreads: boolean;
  canManageExpressions: boolean;
  canManageChannels: boolean;
  /** The thread fills the stage instead of the side column. */
  full: boolean;
  onToggleFull(): void;
  onClose(): void;
  onOpenChannel(channelId: string): void;
  composerRef: RefObject<HTMLTextAreaElement | null>;
}

/**
 * A thread's panel (docs/design/threads.md): in the side column it morphs into the slot the pinned
 * panel uses, and "open full size" gives it the stage (a phone always shows it that way). Its
 * header holds the thread's title, Join or Leave (this device's follow: only followed threads
 * notify), the full-size toggle, the menu and Close; the conversation under it is
 * `ScopedThreadChat`. The menu: Rename and Archive or Unarchive for its creator and managers,
 * Lock and Hide for managers (Hide asks first, it takes the thread away from everyone), and Hide
 * for me for anyone, undone from its toast. A change shows once the backend confirms it and the
 * list is read again; a refusal is a toast.
 */
export function ScopedThreadPanel(props: ScopedThreadPanelProps) {
  const { accountId, spaceId, channel, anchor, initial, created = false, full, onToggleFull, onClose, canSendInThreads } = props;
  const { messages } = useI18n();
  const text = messages.threads;
  const spacesText = messages.scopedSpaces;
  const confirm = useConfirm();
  const channelId = channel.channelId;
  const list = useChannelThreads(spaceId, channelId);
  const listed = list.state.status === "loading" ? null : list.state.data;
  const row = listed?.find((candidate) => candidate.anchor === anchor) ?? null;
  const wasListed = useRef(false);
  if (row !== null) wasListed.current = true;
  // The list says what is there: without the row the thread is gone, unless that row is still coming.
  const gone = listed !== null && row === null && (!created || wasListed.current);
  const thread = row ?? (gone ? null : (initial ?? null));
  const [renaming, setRenaming] = useState(false);
  const phone = isMobileRuntime();

  const fail = useCallback(
    (error: unknown) => {
      toast.show({
        tone: "danger",
        title: text.threadActionFailed,
        description: spacesText.errorMessage(commandErrorCode(error)),
      });
    },
    [spacesText, text.threadActionFailed],
  );
  const update = useCallback(
    async (target: ScopedThreadSummary, change: ScopedThreadUpdate): Promise<boolean> => {
      try {
        await scopedUpdateThread(spaceId, channelId, target.threadId, change);
        list.reload();
        return true;
      } catch (error) {
        fail(error);
        return false;
      }
    },
    [channelId, fail, list, spaceId],
  );
  const follow = useCallback(
    (target: ScopedThreadSummary) => {
      void scopedSetThreadFollowing(spaceId, target.anchor, !target.following).then(list.reload, fail);
    },
    [fail, list.reload, spaceId],
  );
  const hideForMe = useCallback(
    (target: ScopedThreadSummary) => {
      void scopedSetThreadHiddenForMe(spaceId, target.anchor, true).then(() => {
        list.reload();
        onClose();
        toast.show({
          tone: "info",
          title: text.threadHiddenForMe,
          action: {
            label: text.threadUndo,
            onAction: () => void scopedSetThreadHiddenForMe(spaceId, target.anchor, false).then(list.reload, fail),
          },
        });
      }, fail);
    },
    [fail, list.reload, onClose, spaceId, text.threadHiddenForMe, text.threadUndo],
  );
  const hideForEveryone = useCallback(
    async (target: ScopedThreadSummary) => {
      const answer = await confirm({
        title: text.threadHideConfirmTitle,
        description: text.threadHideConfirmDetail,
        confirmLabel: text.threadHideConfirm,
        tone: "danger",
        target: { key: `scoped-thread-hide:${target.threadId}`, isCurrent: () => true },
      });
      if (answer.status === "confirmed" && (await update(target, { hidden: true }))) onClose();
    },
    [confirm, onClose, text, update],
  );

  if (thread === null) {
    return (
      <section {...anatomyProps("section", { "data-scope": "space-thread", "data-part": "root" })} data-full={full ? "" : undefined}>
        <PanelHeader title={text.threadPanelTitle} full={full} phone={phone} onToggleFull={onToggleFull} onClose={onClose} text={text} />
        <div {...anatomyProps("div", { "data-scope": "space-thread", "data-part": "body" })}>
          {gone && <HubEmptyState kind="no-results" size="panel" description={text.threadGone} />}
        </div>
      </section>
    );
  }

  const abilities = threadAbilities(thread, accountId, canSendInThreads);
  const entries: HubMenuEntry[] = [];
  for (const action of threadMenuPlan(thread, abilities)) {
    switch (action) {
      case "rename":
        entries.push({ id: action, label: text.threadRename, onSelect: () => setRenaming(true) });
        break;
      case "archive":
      case "unarchive":
        entries.push({
          id: action,
          label: action === "archive" ? text.threadArchive : text.threadUnarchive,
          onSelect: () => void update(thread, { archived: action === "archive" }),
        });
        break;
      case "autoArchive":
        entries.push({
          kind: "submenu",
          id: action,
          label: text.threadAutoArchive,
          items: [
            {
              kind: "radio-group",
              id: "auto-archive-choices",
              label: text.threadAutoArchive,
              labelHidden: true,
              value: thread.autoArchive,
              items: SCOPED_THREAD_AUTO_ARCHIVE_CHOICES.map((value) => ({
                value,
                label: text.threadAutoArchiveOption(value),
              })),
              onValueChange: (value) => {
                const choice = SCOPED_THREAD_AUTO_ARCHIVE_CHOICES.find((candidate) => candidate === value);
                if (choice !== undefined) void update(thread, { autoArchive: choice });
              },
            },
          ],
        });
        break;
      case "lock":
      case "unlock":
        entries.push({
          id: action,
          label: action === "lock" ? text.threadLock : text.threadUnlock,
          onSelect: () => void update(thread, { locked: action === "lock" }),
        });
        break;
      case "hide":
      case "unhide":
        entries.push({
          id: action,
          label: action === "hide" ? text.threadHide : text.threadUnhide,
          tone: action === "hide" ? "danger" : undefined,
          onSelect: () => (threadMenuAsksFirst(action) ? void hideForEveryone(thread) : void update(thread, { hidden: false })),
        });
        break;
      case "hideForMe":
        if (entries.length > 0) entries.push({ kind: "separator", id: "personal" });
        entries.push({ id: action, label: text.threadHideForMe, onSelect: () => hideForMe(thread) });
        break;
    }
  }

  return (
    <section
      {...anatomyProps("section", { "data-scope": "space-thread", "data-part": "root" })}
      data-full={full ? "" : undefined}
      data-archived={thread.archived ? "" : undefined}
    >
      <PanelHeader
        title={thread.title}
        full={full}
        phone={phone}
        onToggleFull={onToggleFull}
        onClose={onClose}
        text={text}
        actions={
          <>
            <HubButton variant="secondary" size="sm" onClick={() => follow(thread)}>
              {thread.following ? text.threadLeave : text.threadJoin}
            </HubButton>
            <HubMenu
              label={text.threadActions}
              items={entries}
              trigger={{ kind: "icon", icon: <MoreHorizontal size={16} aria-hidden="true" /> }}
            />
          </>
        }
      />
      <div {...anatomyProps("div", { "data-scope": "space-thread", "data-part": "body" })}>
        <ScopedThreadChat
          key={thread.anchor}
          accountId={accountId}
          spaceId={spaceId}
          channel={channel}
          channels={props.channels}
          thread={thread}
          abilities={abilities}
          localName={props.localName}
          contacts={props.contacts}
          ownerAccountId={props.ownerAccountId}
          members={props.members}
          roles={props.roles}
          canDeleteOthers={props.canDeleteOthers}
          canReact={props.canReact}
          canAttachFiles={props.canAttachFiles}
          canManageExpressions={props.canManageExpressions}
          canManageChannels={props.canManageChannels}
          onOpenChannel={props.onOpenChannel}
          onUnarchive={abilities.archive ? () => void update(thread, { archived: false }) : null}
          composerRef={props.composerRef}
        />
      </div>
      <ScopedThreadNameDialog
        open={renaming}
        mode="rename"
        initialTitle={thread.title}
        onClose={() => setRenaming(false)}
        onSubmit={async (title) => {
          if (await update(thread, { title })) {
            setRenaming(false);
            return { ok: true };
          }
          return { ok: false, message: text.threadActionFailed };
        }}
      />
    </section>
  );
}

/**
 * The panel's header row: the title, the thread's actions and full size (not on a phone). Close only
 * at full size, on the stage: in the context column the shell's panel header has the one Close.
 */
function PanelHeader({
  title,
  full,
  phone,
  actions,
  text,
  onToggleFull,
  onClose,
}: {
  title: string;
  full: boolean;
  phone: boolean;
  actions?: ReactNode;
  text: ReturnType<typeof useI18n>["messages"]["threads"];
  onToggleFull(): void;
  onClose(): void;
}) {
  return (
    <header {...anatomyProps("header", { "data-scope": "space-thread", "data-part": "header" })}>
      <h2
        data-type="panel-title"
        data-user-text=""
        data-truncate=""
        {...anatomyProps("h2", { "data-scope": "space-thread", "data-part": "title" })}
      >
        {title}
      </h2>
      {actions}
      {!phone && (
        <HubIconButton
          label={full ? text.threadBackToChannel : text.threadOpenFull}
          size="sm"
          icon={full ? <ArrowLeft aria-hidden="true" /> : <Maximize2 aria-hidden="true" />}
          onClick={onToggleFull}
        />
      )}
      {full && (
        <HubIconButton label={text.threadClose} size="sm" icon={<CloseIcon aria-hidden="true" />} onClick={onClose} />
      )}
    </header>
  );
}
