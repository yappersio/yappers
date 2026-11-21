import { anatomyProps } from "../../shared/ui/anatomy";
// The context menu of a voice participant (test round 1, T12): right-click, the
// Menu key or Shift+F10 on a participant of the voice channel list, the voice
// stage or the voice session opens a volume slider, Mute for me, the volume
// and mute of their soundboard sounds and the person actions every Space
// member menu has. `useVoiceParticipantMenu` gives a row
// what it spreads on its element and what it renders; nothing of the menu --
// its stores, its router and confirmation hooks -- exists while it is closed,
// so a row costs nothing until it is asked. A participant that leaves takes its
// row away, and the menu with it.
//
// A DM call's friend (`DmCallStage.tsx`) has the same menu, opened by a plain click, Enter or
// Space as well (`pressable`): the person shown alone, whose one action it is.
//
// This device's own row has no menu: there is nothing to turn down in oneself.
// The volume belongs to the person, not to the device: a person on two devices
// has one volume, and one mute (`VoiceLocalMuteFlag` says so on every row).

import { VolumeX } from "lucide-react";
import {
  useCallback,
  useMemo,
  useRef,
  useState,
  type HTMLAttributes,
  type KeyboardEvent,
  type MouseEvent,
  type ReactNode,
} from "react";

import type { ContactSnapshot } from "../../bridge/backend";
import { usePersonProfileHost } from "../profile/PersonProfileHost";
import { useI18n } from "../../i18n/I18nProvider";
import {
  HubContextMenuLayer,
  type ContextMenuPosition,
  type HubMenuEntry,
} from "../../shared/ui/primitive/HubMenu";
import { useCanonicalStore } from "../../state/canonical/canonicalStore";

import { useScopedMemberMenuItems } from "./ScopedMemberContextMenu";
import { opensContextMenu } from "./ScopedMemberRow";
import { relationItem } from "./memberRowActions";
import { memberRelationActions, useMemberRelation, type MemberRelation } from "./memberRelation";
import {
  DEFAULT_PEER_VOLUME,
  peerVolumeSender,
  scopedVoicePeerVolumesStore,
  usePeerVolume,
  useScopedVoicePeerVolumesStore,
} from "./scopedVoicePeerVolumes";
import { voiceFriendRequests, useVoiceFriendRequestSending } from "./voiceFriendRequests";
import { voiceParticipantMenuEntries } from "./voiceParticipantMenu";
import { useLocalAccountId } from "./useInviteFlow";
import {
  DEFAULT_SOUNDBOARD_SETTINGS,
  soundboardStore,
  useSoundboardAccount,
  useSoundboardStore,
} from "../soundboard/soundboardStore";
import { useSoundboardActions } from "../soundboard/useSoundboard";

/** Who a participant's menu is about. */
export interface VoiceParticipantMenuTarget {
  accountId: string;
  /** The name the row shows, for the menu's name and its messages. */
  name: string;
  /** This device's own row, which has no menu. */
  isLocal: boolean;
  /**
   * The Space the participant is in: a friend request goes through the
   * person's member card there. `null` offers the volume and the mute only.
   */
  spaceId: string | null;
  /** A click, Enter or Space opens the menu too: the element acts as its button. */
  pressable?: boolean;
  /** The person's link in words, the menu's first line (`voicePathLabel`). */
  detail?: string | null;
}

/** What the participant's element takes to open the menu and be reached by keyboard. */
export type VoiceParticipantMenuTargetProps = Pick<
  HTMLAttributes<HTMLElement>,
  "onContextMenu" | "onKeyDown" | "onClick" | "tabIndex" | "role" | "aria-haspopup"
>;

export interface VoiceParticipantMenu {
  /** Whether this row has a menu at all; this device's own row does not. */
  available: boolean;
  targetProps: VoiceParticipantMenuTargetProps;
  /** The open menu, else nothing; rendered inside the element, it opens in the floating layer. */
  layer: ReactNode;
}

interface MenuSession {
  position: ContextMenuPosition;
  anchor: HTMLElement | null;
}

const NO_MENU: VoiceParticipantMenu = { available: false, targetProps: {}, layer: null };
const NO_ITEMS: readonly HubMenuEntry[] = [];
const NO_CONTACTS: readonly ContactSnapshot[] = [];

export function useVoiceParticipantMenu(target: VoiceParticipantMenuTarget): VoiceParticipantMenu {
  const pressable = target.pressable === true;
  const profile = usePersonProfileHost();
  const opener = useRef<HTMLElement | null>(null);
  const [session, setSession] = useState<MenuSession | null>(null);
  const onClose = useCallback(() => setSession(null), []);
  const openAtPointer = useCallback((event: MouseEvent<HTMLElement>) => {
    // The open menu floats in a layer of its own, but its events still bubble here through React.
    if (!event.currentTarget.contains(event.target as Node)) return;
    event.preventDefault();
    // Focus goes to the element first, so it comes back to it when the menu closes.
    event.currentTarget.focus({ preventScroll: true });
    opener.current = event.currentTarget;
    setSession({ position: { x: event.clientX, y: event.clientY }, anchor: null });
  }, []);
  const onKeyDown = useCallback(
    (event: KeyboardEvent<HTMLElement>) => {
      if (event.target !== event.currentTarget) return;
      const presses = pressable && (event.key === "Enter" || event.key === " ");
      if (!presses && !opensContextMenu(event.key, event.shiftKey)) return;
      event.preventDefault();
      const rect = event.currentTarget.getBoundingClientRect();
      opener.current = event.currentTarget;
      setSession({ position: { x: rect.left, y: rect.bottom }, anchor: event.currentTarget });
    },
    [pressable],
  );
  const openProfile = useCallback(() => {
    if (profile === null || target.accountId.trim().length === 0) return;
    setSession(null);
    profile(target.accountId, opener.current, target.spaceId ?? undefined);
  }, [profile, target.accountId, target.spaceId]);
  const profileAvailable = profile !== null && target.accountId.trim().length > 0;
  if (target.isLocal) return NO_MENU;
  return {
    available: true,
    targetProps: pressable
      ? {
          onContextMenu: openAtPointer,
          onClick: openAtPointer,
          onKeyDown,
          tabIndex: 0,
          role: "button",
          "aria-haspopup": "menu",
        }
      : { onContextMenu: openAtPointer, onKeyDown, tabIndex: 0 },
    layer:
      session === null ? null : (
        <VoiceParticipantMenuLayer
          target={target}
          session={session}
          onOpenProfile={profileAvailable ? openProfile : null}
          onClose={onClose}
        />
      ),
  };
}

function VoiceParticipantMenuLayer({
  target,
  session,
  onOpenProfile,
  onClose,
}: {
  target: VoiceParticipantMenuTarget;
  session: MenuSession;
  onOpenProfile: (() => void) | null;
  onClose(): void;
}) {
  return target.spaceId === null ? (
    <ParticipantMenu target={target} session={session} relationItems={NO_ITEMS}
      onOpenProfile={onOpenProfile} onClose={onClose} />
  ) : (
    <RelationMenu target={target} spaceId={target.spaceId} session={session}
      onOpenProfile={onOpenProfile} onClose={onClose} />
  );
}

/**
 * The menu with the person actions: the reader's standing with the person
 * (`memberRelationActions`) decides which show, and each runs as it does in
 * the members panel. A friend request is answered after the menu has closed,
 * so its outcome is announced, or raised as a toast when it was refused.
 */
function RelationMenu({
  target,
  spaceId,
  session,
  onOpenProfile,
  onClose,
}: {
  target: VoiceParticipantMenuTarget;
  spaceId: string;
  session: MenuSession;
  onOpenProfile: (() => void) | null;
  onClose(): void;
}) {
  const { messages } = useI18n();
  const localAccountId = useCanonicalStore((state) =>
    state.loadState.kind === "ready" && state.loadState.snapshot.account.state === "ready"
      ? state.loadState.snapshot.account.accountId
      : "",
  );
  const localName = useCanonicalStore((state) =>
    state.loadState.kind === "ready" && state.loadState.snapshot.account.state === "ready"
      ? (state.loadState.snapshot.account.profile?.displayName ?? null)
      : null,
  );
  const contacts = useCanonicalStore((state) =>
    state.loadState.kind === "ready" && state.loadState.snapshot.account.state === "ready"
      ? state.loadState.snapshot.account.contacts
      : NO_CONTACTS,
  );
  const acceptSnapshot = useCanonicalStore((state) => state.acceptSnapshot);
  const relation = useMemberRelation(localAccountId, spaceId, localName, acceptSnapshot);
  const { accountId, name } = target;
  const sending = useVoiceFriendRequestSending(accountId);
  const standing: MemberRelation =
    contacts.find((contact) => contact.accountId === accountId)?.state ?? null;

  const addFriend = useCallback(
    (id: string, memberName: string): void => {
      void voiceFriendRequests.send({
        spaceId,
        accountId: id,
        name: memberName,
        localName,
        onSnapshot: acceptSnapshot,
        text: {
          sent: messages.shortCodes.memberRequestSent,
          failed: messages.shortCodes.memberRequestFailed,
          error: messages.people.error,
          notice: (kind) => {
            const copy = messages.people.requestNotice[kind];
            return { title: copy.title, description: copy.detail };
          },
        },
      });
    },
    [acceptSnapshot, localName, messages, spaceId],
  );
  // The member's own menu (0.0.1 test #98), the same as in the members panel; a person this
  // device has not loaded as a member keeps the person actions alone.
  const member = useScopedMemberMenuItems(spaceId, accountId, addFriend);
  const personItems = useMemo(
    () =>
      memberRelationActions(standing).map((action) =>
        relationItem(
          action,
          action === "addFriend" ? () => addFriend(accountId, name) : () => relation.onRelation(action, accountId, name),
          messages.scopedSpaces,
          sending,
        ),
      ),
    [accountId, addFriend, messages, name, relation, sending, standing],
  );
  const items = member.items.length > 0 ? member.items : personItems;

  return (
    <>
      <ParticipantMenu target={target} session={session} relationItems={items}
        onOpenProfile={onOpenProfile} onClose={onClose} />
      {member.dialog}
    </>
  );
}

/** The volume and mute of a person, with `relationItems` below them. */
function ParticipantMenu({
  target,
  session,
  relationItems,
  onOpenProfile,
  onClose,
}: {
  target: VoiceParticipantMenuTarget;
  session: MenuSession;
  relationItems: readonly HubMenuEntry[];
  onOpenProfile: (() => void) | null;
  onClose(): void;
}) {
  const { messages } = useI18n();
  const text = messages.voice;
  const { accountId, name } = target;
  const volume = usePeerVolume(accountId);
  const failureCode = useScopedVoicePeerVolumesStore((state) => state.failures[accountId] ?? null);
  useSoundboardAccount(useLocalAccountId());
  const sounds = useSoundboardStore((state) => state.settings.peers[accountId]) ?? DEFAULT_SOUNDBOARD_SETTINGS;
  const soundboard = useSoundboardActions();

  const entries = useMemo(() => {
    // A handler reads the store, not the value it was made with: a drag and a mute cross.
    const current = () =>
      scopedVoicePeerVolumesStore.getState().volumes[accountId] ?? DEFAULT_PEER_VOLUME;
    const currentSounds = () => {
      const setting = soundboardStore.getState().settings.peers[accountId] ?? DEFAULT_SOUNDBOARD_SETTINGS;
      return { muted: setting.muted, gainPercent: setting.gainPercent };
    };
    return voiceParticipantMenuEntries({
      text,
      volume,
      failureCode,
      relationItems,
      detail: target.detail,
      onOpenProfile,
      onVolumeChange: (gainPercent) =>
        peerVolumeSender.set(accountId, { gainPercent, muted: current().muted }, false),
      onVolumeCommit: (gainPercent) =>
        peerVolumeSender.set(accountId, { gainPercent, muted: current().muted }, true),
      onToggleMute: () =>
        peerVolumeSender.set(
          accountId,
          { gainPercent: current().gainPercent, muted: !current().muted },
          true,
        ),
      soundboard: {
        setting: { muted: sounds.muted, gainPercent: sounds.gainPercent },
        onVolumeChange: (gainPercent) =>
          soundboard.setPeer(accountId, { ...currentSounds(), gainPercent }, false),
        onVolumeCommit: (gainPercent) =>
          soundboard.setPeer(accountId, { ...currentSounds(), gainPercent }, true),
        onToggleMute: () =>
          soundboard.setPeer(accountId, { ...currentSounds(), muted: !currentSounds().muted }, true),
      },
    });
  }, [accountId, failureCode, onOpenProfile, relationItems, text, volume, target.detail, sounds, soundboard]);

  return (
    <HubContextMenuLayer
      label={text.participantActions(name)}
      items={entries}
      position={session.position}
      anchor={session.anchor}
      onClose={onClose}
    />
  );
}

/**
 * The flag a person muted on this device wears in the surface named by
 * `scope` (`voice-participant`, `voice-tile`, ...), so their silence has a
 * reason; nothing for anyone else.
 */
export function VoiceLocalMuteFlag({ accountId, scope }: { accountId: string; scope: string }) {
  const muted = useScopedVoicePeerVolumesStore((state) => state.volumes[accountId]?.muted === true);
  return muted ? <VoiceLocalMuteBadge scope={scope} /> : null;
}

/** The flag itself, presentational so it renders without the store. */
export function VoiceLocalMuteBadge({ scope }: { scope: string }) {
  const { messages } = useI18n();
  return (
    <span
      {...anatomyProps("span", {
"data-scope": scope,
"data-part": "flag",
"data-flag": "local-mute",
"role": "img",
"aria-label": messages.voice.mutedForMe
})}
    >
      <VolumeX aria-hidden="true" size={14} />
    </span>
  );
}
