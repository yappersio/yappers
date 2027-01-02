// The forward picker (Telegram-like): one dialog over the app, mounted once. It lists the chats a
// message can go to -- friends, groups, then each Space's text channels the reader may write in --
// with a search above and a tick per chat, up to FORWARD_TARGET_LIMIT. Forward sends the message
// to each ticked chat as the reader's own new message (`runForward`) and ends with one toast.
// The chat the message comes from is not offered; nor is a locked chat while its session is shut.
// The lock of the chat the message comes from ends the forward: the picker and its payload go, and
// the chats not sent to yet are not sent to.

import { Hash, Users } from "lucide-react";
import { presentCommandError } from "../../i18n/commandErrors";
import { useEffect, useMemo, useState } from "react";
import { useStore } from "zustand";

import { scopedChannelPermissions } from "../../bridge/scopedChannelPermissionsBridge";
import { scopedListSpaces, scopedSpaceChannels } from "../../bridge/scopedSpacesBridge";
import type { ContactSnapshot } from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { shortId } from "../../shared/format/shortId";
import { HubDialog } from "../../shared/ui/overlay/HubDialog";
import { toast } from "../../shared/ui/overlay/toast";
import { HubAvatar } from "../../shared/ui/primitive/HubAvatar";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubCheckbox } from "../../shared/ui/primitive/HubCheckbox";
import { HubSearchField } from "../../shared/ui/primitive/HubSearchField";
import { useCanonicalStore, type CanonicalState } from "../../state/canonical/canonicalStore";
import { chatLockHiddenFor, useChatLockHides, useChatLockState } from "../chatLock/chatLockStore";
import { useGroups } from "../groups/groupData";
import { useGroupLabel } from "../groups/groupMembers";
import {
  FORWARD_TARGET_LIMIT,
  forwardNeedsAttach,
  forwardSections,
  failedForwards,
  forwardSummary,
  isSourceChat,
  searchTargets,
  targetKey,
  toggleTarget,
  type ForwardTarget,
} from "./forwardModel";
import { runForward } from "./forwardRun";
import { forwardOriginKey, forwardStore, type ForwardRequest } from "./forwardStore";

const NO_CONTACTS: readonly ContactSnapshot[] = [];
const selectContacts = (state: CanonicalState) =>
  state.loadState.kind === "ready" && state.loadState.snapshot.account.state === "ready"
    ? state.loadState.snapshot.account.contacts : NO_CONTACTS;
const selectAccount = (state: CanonicalState) =>
  state.loadState.kind === "ready" && state.loadState.snapshot.account.state === "ready"
    ? state.loadState.snapshot.account.accountId : null;

/**
 * The Space channels the reader may write in, read once per opening; groups come from the group
 * list. A forward that carries a file lists only the channels where the reader holds
 * `attach_files` (the channel's own permissions, which its overrides adjust; the Space's own when
 * the channel's do not read).
 */
function useSpaceTargets(open: boolean, groupIds: ReadonlySet<string>, needsAttach: boolean): { targets: ForwardTarget[]; loading: boolean } {
  const [state, setState] = useState<{ targets: ForwardTarget[]; loading: boolean }>({ targets: [], loading: false });
  const groupKey = [...groupIds].sort().join(",");
  useEffect(() => {
    if (!open) return undefined;
    let live = true;
    setState({ targets: [], loading: true });
    void (async () => {
      const targets: ForwardTarget[] = [];
      try {
        const { spaces } = await scopedListSpaces();
        for (const space of spaces) {
          if (!space.isMember || space.archived || groupIds.has(space.spaceId)) continue;
          try {
            const { channels } = await scopedSpaceChannels(space.spaceId);
            for (const channel of channels) {
              if (channel.channelType !== "text" || channel.mode !== "read_write") continue;
              if (needsAttach) {
                const held = await scopedChannelPermissions(space.spaceId, channel.channelId)
                  .then((answer) => answer.permissions, () => space.permissions);
                if (!held.includes("attach_files")) continue;
              }
              targets.push({ kind: "channel", spaceId: space.spaceId, channelId: channel.channelId, name: channel.name, spaceName: space.name, group: false });
            }
          } catch {
            // A Space whose channels do not read now is left out of this opening.
          }
        }
      } catch {
        // No Spaces list: friends and groups still show.
      }
      if (live) setState({ targets, loading: false });
    })();
    return () => { live = false; };
    // `groupKey` names the group set; the set object is rebuilt each render.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open, groupKey, needsAttach]);
  return state;
}

function friendName(contact: ContactSnapshot): string {
  const name = contact.profile?.displayName.trim() ?? "";
  return name === "" ? shortId(contact.accountId) : name;
}

/**
 * Mounted once by the app: draws the picker while a forward is asked for. The last request stays
 * held after closing, so the window plays its exit with the same content; each new request starts
 * a clean picker.
 */
export function ForwardOwner() {
  const request = useStore(forwardStore, (state) => state.request);
  const account = useCanonicalStore(selectAccount);
  const [held, setHeld] = useState<{ request: ForwardRequest; key: number } | null>(null);
  // Behind its chat's lock nothing of a request is kept, not even for the exit.
  const source = request ?? held?.request ?? null;
  const sourceHidden = useChatLockHides(source === null ? null : forwardOriginKey(source));
  if (sourceHidden) {
    if (held !== null) setHeld(null);
  } else if (request !== null && held?.request !== request) setHeld({ request, key: (held?.key ?? 0) + 1 });
  // A switch of account (or a lock that drops the account), and the source's lock, close the picker.
  useEffect(() => {
    if (request !== null && (request.accountId !== account || sourceHidden)) forwardStore.getState().close(request);
  }, [account, request, sourceHidden]);
  if (held === null || sourceHidden) return null;
  return (
    <ForwardDialog key={held.key} request={held.request}
      open={request === held.request && request.accountId === account}
      onClose={() => forwardStore.getState().close(held.request)} />
  );
}

function ForwardDialog({ request, open, onClose }: { request: ForwardRequest; open: boolean; onClose(): void }) {
  const { messages, locale } = useI18n();
  const copy = messages.forward;
  const contacts = useCanonicalStore(selectContacts);
  const { groups } = useGroups(request.accountId);
  const labelOf = useGroupLabel();
  const [query, setQuery] = useState("");
  const [ticks, setChosen] = useState<ForwardTarget[]>([]);
  const [limited, setLimited] = useState(false);
  const [failures, setFailures] = useState<ReturnType<typeof failedForwards>>([]);
  const [sending, setSending] = useState(false);
  const groupIds = useMemo(() => new Set(groups.map((group) => group.groupId)), [groups]);
  const spaces = useSpaceTargets(open, groupIds, forwardNeedsAttach(request.payload));

  const lock = useChatLockState();
  const targets = useMemo(() => {
    const people: ForwardTarget[] = contacts
      .filter((contact) => contact.state === "accepted" && !chatLockHiddenFor(lock, `dm:${contact.accountId}`))
      .map((contact) => ({ kind: "dm", peerAccountId: contact.accountId, name: friendName(contact) }));
    const groupTargets: ForwardTarget[] = groups
      .filter((group) => !group.archived && !group.locked && !chatLockHiddenFor(lock, `group:${group.groupId}`))
      .map((group) => ({ kind: "channel", spaceId: group.groupId, channelId: group.textChannelId, name: labelOf(group), spaceName: "", group: true }));
    return [...people, ...groupTargets, ...spaces.targets].filter((target) => !isSourceChat(target, request.origin));
  }, [contacts, groups, labelOf, lock, request.origin, spaces.targets]);

  // A chat that locks while the picker is open leaves it: its row, its tick and its failure.
  const reachable = (target: ForwardTarget) => !chatLockHiddenFor(lock, target.kind === "dm" ? `dm:${target.peerAccountId}` : `group:${target.spaceId}`);
  const chosen = ticks.filter(reachable);
  const shown = searchTargets(targets, query);
  const sections = forwardSections(shown);
  const ticked = new Set(chosen.map(targetKey));

  const close = () => {
    if (sending) return;
    onClose();
  };
  const toggle = (target: ForwardTarget, next: boolean) => {
    const result = toggleTarget(chosen, target, next);
    setChosen(result.chosen);
    setLimited(result.limited);
  };
  const send = async () => {
    if (sending || chosen.length === 0) return;
    setSending(true);
    const outcomes = await runForward(request.payload, chosen, () => forwardStore.getState().request === request);
    const summary = forwardSummary(outcomes);
    toast.show({
      tone: summary.tone,
      title: summary.kind === "sent" ? copy.sent(summary.sent) : summary.kind === "partly" ? copy.partlyFailed(summary.failed, outcomes.length) : copy.failed,
      dedupeKey: "forward-result",
    });
    setSending(false);
    if (summary.failed > 0) {
      const failed = failedForwards(outcomes);
      setChosen(failed.map(({ target }) => target));
      setLimited(false);
      setQuery("");
      setFailures(failed);
      return;
    }
    onClose();
  };

  const failureLines = failures.filter(({ target }) => reachable(target)).map(({ target, errorCode }) => {
    const reason = presentCommandError(locale, errorCode);
    const name = target.kind === "channel" && !target.group ? copy.channel(target.name, target.spaceName) : target.name;
    return reason.detailCode === null ? name + " · " + reason.message : name;
  });
  const note = limited ? copy.limitReached(FORWARD_TARGET_LIMIT) : copy.chosen(chosen.length, FORWARD_TARGET_LIMIT);
  return (
    <HubDialog
      open={open}
      onClose={close}
      title={copy.title}
      size="md"
      closeLabel={messages.common.close}
      dismissLocked={sending}
      busy={sending}
      footer={
        <>
          <HubButton type="button" variant="secondary" disabled={sending} onClick={close}>{copy.cancel}</HubButton>
          <HubButton type="button" variant="primary" disabled={chosen.length === 0}
            state={sending ? "busy" : "idle"} busyLabel={copy.sending} onClick={() => void send()}>
            {chosen.length === 0 ? copy.send : copy.sendTo(chosen.length)}
          </HubButton>
        </>
      }
    >
      <div data-scope="forward-picker" data-part="root" className="hub-has-scope hub-scope-forward-picker hub-has-part hub-part-root">
        <HubSearchField
          value={query}
          onValueChange={setQuery}
          label={copy.search}
          placeholder={copy.search}
          clearLabel={copy.clearSearch}
          resultCountLabel={copy.resultCount(shown.length)}
          disabled={sending}
        />
        {sections.length === 0 ? (
          <p data-scope="forward-picker" data-part="none" data-type="caption" className="hub-has-scope hub-scope-forward-picker hub-has-part hub-part-none">
            {spaces.loading ? copy.loading : copy.noMatch(query.trim())}
          </p>
        ) : (
          <div role="group" aria-label={copy.listLabel} aria-busy={spaces.loading || undefined} data-scope="forward-picker" data-part="list"
            className="hub-has-scope hub-scope-forward-picker hub-has-part hub-part-list">
            {sections.map((section) => (
              <section key={section.key} data-scope="forward-picker" data-part="section" className="hub-has-scope hub-scope-forward-picker hub-has-part hub-part-section">
                <h3 data-scope="forward-picker" data-part="heading" data-type="caption" data-truncate=""
                  className="hub-has-scope hub-scope-forward-picker hub-has-part hub-part-heading">
                  {section.kind === "people" ? copy.people : section.kind === "groups" ? copy.groups : section.title}
                </h3>
                <ul role="list" data-scope="forward-picker" data-part="rows" className="hub-has-scope hub-scope-forward-picker hub-has-part hub-part-rows">
                  {section.targets.map((target) => (
                    <li key={targetKey(target)} data-scope="forward-picker" data-part="item" className="hub-has-scope hub-scope-forward-picker hub-has-part hub-part-item">
                      <HubCheckbox
                        checked={ticked.has(targetKey(target))}
                        disabled={sending}
                        onCheckedChange={(next) => toggle(target, next)}
                        label={
                          <span data-scope="forward-picker" data-part="chat" className="hub-has-scope hub-scope-forward-picker hub-has-part hub-part-chat">
                            {target.kind === "dm" ? (
                              <HubAvatar seed={target.peerAccountId} name={target.name} size="sm" standalone={false} />
                            ) : (
                              <span aria-hidden="true" data-scope="forward-picker" data-part="glyph" className="hub-has-scope hub-scope-forward-picker hub-has-part hub-part-glyph">
                                {target.group ? <Users size={12} /> : <Hash size={12} />}
                              </span>
                            )}
                            <span data-scope="forward-picker" data-part="name" data-truncate="" className="hub-has-scope hub-scope-forward-picker hub-has-part hub-part-name">
                              {target.name}
                            </span>
                          </span>
                        }
                      />
                    </li>
                  ))}
                </ul>
              </section>
            ))}
          </div>
        )}
        {failureLines.length > 0 && <p role="alert">{copy.failed} {failureLines.join(", ")}</p>}
        <p role="status" data-scope="forward-picker" data-part="note" data-tone={limited ? "warning" : "neutral"} data-type="caption"
          className="hub-has-scope hub-scope-forward-picker hub-has-part hub-part-note">
          {note}
        </p>
      </div>
    </HubDialog>
  );
}
