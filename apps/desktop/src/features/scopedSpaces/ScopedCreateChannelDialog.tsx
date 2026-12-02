import { useEffect, useReducer, useRef, useState } from "react";
import { useNavigate } from "react-router";

import { buildSpaceChannelRoute, productLocationState } from "../../app/router/routeDescriptors";
import type { ScopedCategorySummary } from "../../bridge/scopedSpacesBridge";
import { webxdcAppRoom } from "../../bridge/webxdcBridge";
import { commandErrorMessage } from "../../i18n/commandErrors";
import { useI18n } from "../../i18n/I18nProvider";
import { toast } from "../../shared/ui/overlay/toast";
import { rememberCatalogSource } from "../webxdc/catalogSources";
import type { YappPick } from "../webxdc/useYappPicker";

import { ScopedCreateChannelDialogView } from "./ScopedCreateChannelDialogView";
import { createChannelAndSetApp, createdChannelOutcome } from "./scopedCreateChannelApp";
import {
  CREATE_CHANNEL_START,
  createChannelReducer,
  listedCategoryId,
  type CreateChannelProgress,
} from "./scopedCreateChannelFlow";
import { fetchScopedSpaceMembers, fetchScopedSpaceRoles } from "./scopedSpaceQueries";
import { scopedSpaceCapabilities } from "./scopedSpaceCapabilities";
import {
  SCOPED_SPACE_LIST_KEY,
  scopedChannelsKey,
  scopedMembersKey,
  scopedRolesKey,
} from "./scopedSpaceQueryRuntime";
import { scopedSpaceQueryStore, useScopedSpaceQuery } from "./scopedSpaceQueryStore";

const NO_CATEGORIES: readonly ScopedCategorySummary[] = [];

/**
 * Create channel (design-system 10.7, md; plan slice F): the channel kind as
 * choice cards (Text, "Messages and files"; Voice, "Talk live"; Announcement,
 * "Everyone reads, chosen people write"), chosen for good, then the name and
 * an optional icon shown before it (test round 1, T19). The optional "Channel
 * settings" section carries the category, as a select, once the Space has
 * categories; the topic the channel header shows; the slow mode; and, for a
 * text or voice channel, a private switch that opens the picker of who reads
 * and writes it -- for an announcement channel the picker of who writes it,
 * in the same (initially closed) settings section (`ScopedChannelAccessFields`). The Space's members and roles
 * are fetched when the dialog opens, for that picker. The dialog closes, and a
 * new text or announcement channel opens, only once the backend confirms the
 * creation and every optional setting it carries; a typed refusal, or a
 * setting left unsaved, shows in the feedback slot. The topic and slow mode
 * are saved after the creation, then a chosen category is a move: if one
 * fails the channel exists, Try again repeats only the steps owed and Skip
 * leaves. A new voice channel is not opened: it appears in the list, where one
 * click joins it.
 */
export function ScopedCreateChannelDialog({
  accountId,
  spaceId,
  open,
  initialCategoryId = null,
  canInstallApps = false,
  onClose,
}: {
  accountId: string;
  spaceId: string;
  open: boolean;
  /** The category the form starts in, when it was opened from a category's "+" (test round 1, T29b). */
  initialCategoryId?: string | null;
  /** The local account holds `install_app`: an app room's Yapp can be chosen in this dialog. */
  canInstallApps?: boolean;
  onClose(): void;
}) {
  const { messages, locale } = useI18n();
  const navigate = useNavigate();
  const [state, dispatch] = useReducer(createChannelReducer, CREATE_CHANNEL_START);
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [appPick, setAppPick] = useState<YappPick | null>(null);
  const nameRef = useRef<HTMLInputElement>(null);
  const topicRef = useRef<HTMLTextAreaElement>(null);
  const nameValue = useRef("");
  const suggestedName = useRef<string | null>(null);
  const progress = useRef<CreateChannelProgress>({ topic: false, slowMode: false, app: false });
  nameValue.current = state.name;
  const membersEntry = useScopedSpaceQuery(accountId, scopedMembersKey(spaceId));
  const rolesEntry = useScopedSpaceQuery(accountId, scopedRolesKey(spaceId));
  const channelsEntry = useScopedSpaceQuery(accountId, scopedChannelsKey(spaceId));
  // A channel made in a category follows it from the start when its creator may set permissions.
  const listEntry = useScopedSpaceQuery(accountId, SCOPED_SPACE_LIST_KEY);
  const canManageRoles = scopedSpaceCapabilities(
    listEntry?.kind === "spaceList" ? (listEntry.spaces.find((space) => space.spaceId === spaceId) ?? null) : null,
  ).manageRoles;
  const members = membersEntry?.kind === "members" ? membersEntry.members : [];
  const roles = rolesEntry?.kind === "roles" ? rolesEntry.roles : [];
  const categories = channelsEntry?.kind === "channels" ? channelsEntry.categories : NO_CATEGORIES;
  const loading =
    membersEntry === null ||
    rolesEntry === null ||
    membersEntry.status === "loading" ||
    rolesEntry.status === "loading";

  // Each opening starts empty, in the category it was opened from, with its settings closed.
  useEffect(() => {
    if (!open) return;
    progress.current = { topic: false, slowMode: false, app: false };
    dispatch({ kind: "open", categoryId: initialCategoryId });
    setSettingsOpen(false);
    setAppPick(null);
    suggestedName.current = null;
    void fetchScopedSpaceMembers(scopedSpaceQueryStore, spaceId);
    void fetchScopedSpaceRoles(scopedSpaceQueryStore, spaceId);
  }, [initialCategoryId, open, spaceId]);

  // A topic too long shows inside the optional section: open it, then put the caret in the field.
  useEffect(() => {
    if (state.topicError === null) return;
    if (!settingsOpen) {
      setSettingsOpen(true);
      return;
    }
    topicRef.current?.focus();
  }, [settingsOpen, state.topicError]);

  /** Ends the dialog; a new text or announcement channel opens. */
  function finish(channelId: string) {
    onClose();
    if (state.channelKind !== "voice") {
      void navigate(buildSpaceChannelRoute(spaceId, channelId), {
        state: productLocationState(accountId),
      });
    }
  }

  /** A picked Yapp becomes the room's name while the field is empty or still the last suggestion. */
  function chooseApp(picked: YappPick) {
    const typed = nameValue.current;
    if (typed.trim().length === 0 || typed === suggestedName.current) {
      suggestedName.current = picked.name;
      nameValue.current = picked.name;
      dispatch({ kind: "name", value: picked.name });
    }
    setAppPick(picked);
    nameRef.current?.focus({ preventScroll: true });
  }

  /** Records a catalog choice under the room's pinned instance, for App info's source line. */
  async function rememberAppSource(picked: YappPick | null, channelId: string) {
    if (picked?.catalog == null) return;
    try {
      const room = await webxdcAppRoom(spaceId, channelId);
      if (room.pin?.instance != null) rememberCatalogSource(room.pin.instance, picked.catalog);
    } catch {
      // The source badge is a convenience; the pinned app itself is already set.
    }
  }

  return (
    <ScopedCreateChannelDialogView
      spaceId={spaceId}
      open={open}
      state={state}
      categories={categories}
      members={members}
      roles={roles}
      loading={loading}
      nameRef={nameRef}
      topicRef={topicRef}
      settingsOpen={settingsOpen}
      onSettingsOpenChange={setSettingsOpen}
      canInstallApps={canInstallApps}
      appPick={appPick}
      dirty={
        state.createdChannelId === null &&
        (state.name.length > 0 ||
          state.channelKind !== "text" ||
          state.icon !== null ||
          state.topic.length > 0 ||
          state.slowModeSeconds > 0 ||
          state.categoryId !== initialCategoryId ||
          state.isPrivate ||
          appPick !== null)
      }
      onNameChange={(value) => dispatch({ kind: "name", value })}
      onChannelTypeChange={(value) => dispatch({ kind: "type", value })}
      onIconChange={(value) => dispatch({ kind: "icon", value })}
      onTopicChange={(value) => dispatch({ kind: "topic", value })}
      onSlowModeChange={(value) => dispatch({ kind: "slowMode", value })}
      onCategoryChange={(value) => dispatch({ kind: "category", value })}
      categoryNote={!canManageRoles}
      onPrivateChange={(value) => dispatch({ kind: "private", value })}
      onToggle={(grantee, checked) => dispatch({ kind: "grantee", grantee, checked })}
      onAppPick={chooseApp}
      onClose={() =>
        state.createdChannelId === null ? onClose() : finish(state.createdChannelId)
      }
      onSubmit={async () => {
        const roomApp = state.channelKind === "app" && canInstallApps ? appPick : null;
        if (state.channelKind === "app" && canInstallApps && roomApp === null) {
          return { ok: false, message: messages.createForms.roomAppPickFirst };
        }
        const attempt = await createChannelAndSetApp(
          { ...state, categoryId: listedCategoryId(categories, state.categoryId) },
          spaceId,
          messages,
          canManageRoles,
          progress.current,
          roomApp,
        );
        switch (attempt.kind) {
          case "nameError":
            dispatch({ kind: "nameError", message: attempt.message });
            nameRef.current?.focus();
            return undefined;
          case "topicError":
            dispatch({ kind: "topicError", message: attempt.message });
            return undefined;
          case "failed":
            return { ok: false, message: attempt.message };
          case "created": {
            dispatch({ kind: "created", channelId: attempt.channelId });
            const outcome = createdChannelOutcome(attempt, messages);
            if (outcome.appFailed) {
              const reason = attempt.appErrorCode == null
                ? ""
                : ` ${commandErrorMessage(locale, attempt.appErrorCode)}`;
              toast.show({
                tone: "warning",
                title: messages.createForms.roomAppSetFailedTitle,
                description: `${messages.createForms.roomAppSetFailedLine}${reason}`,
              });
            }
            if (progress.current.app) await rememberAppSource(appPick, attempt.channelId);
            if (outcome.close) {
              if (attempt.unsynced) toast.show({ tone: "info", title: messages.createForms.channelNotSyncedToast });
              finish(attempt.channelId);
              return { ok: true };
            }
            // The steps still owed live in the section: keep it open so they can be seen and retried.
            setSettingsOpen(true);
            return { ok: false, message: outcome.feedback ?? messages.createForms.roomAppSetFailedLine };
          }
        }
      }}
    />
  );
}
