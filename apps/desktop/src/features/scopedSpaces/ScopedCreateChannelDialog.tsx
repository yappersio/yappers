import { Blocks, Hash, Megaphone, MessagesSquare, Volume2 } from "lucide-react";
import { useEffect, useReducer, useRef, useState, type RefObject } from "react";
import { useNavigate } from "react-router";

import { buildSpaceChannelRoute, productLocationState } from "../../app/router/routeDescriptors";
import type { ScopedChannelGrantee } from "../../bridge/scopedChannelAccessBridge";
import type { ScopedRoleSummary } from "../../bridge/scopedRolesBridge";
import type { ScopedCategorySummary, ScopedSpaceMember } from "../../bridge/scopedSpacesBridge";
import { toast } from "../../shared/ui/overlay/toast";
import { useI18n } from "../../i18n/I18nProvider";
import { HubFormDialog, type FormSubmitResult } from "../../shared/ui/overlay/HubFormDialog";
import { HubChoiceCards } from "../../shared/ui/primitive/HubChoiceCards";
import { HubField } from "../../shared/ui/primitive/HubField";
import { HubTextField } from "../../shared/ui/primitive/HubTextField";

import { ScopedCreateChannelSettings } from "./ScopedCreateChannelSettings";
import { ScopedIconField } from "./ScopedIconField";
import {
  attemptCreateChannel,
  CHANNEL_NAME_MAX_BYTES,
  CREATE_CHANNEL_START,
  createChannelReducer,
  listedCategoryId,
  SCOPED_CHANNEL_KINDS,
  type CreateChannelProgress,
  type CreateChannelState,
  type ScopedChannelKind,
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
  onClose,
}: {
  accountId: string;
  spaceId: string;
  open: boolean;
  /** The category the form starts in, when it was opened from a category's "+" (test round 1, T29b). */
  initialCategoryId?: string | null;
  onClose(): void;
}) {
  const { messages } = useI18n();
  const navigate = useNavigate();
  const [state, dispatch] = useReducer(createChannelReducer, CREATE_CHANNEL_START);
  const [settingsOpen, setSettingsOpen] = useState(false);
  const nameRef = useRef<HTMLInputElement>(null);
  const topicRef = useRef<HTMLTextAreaElement>(null);
  const progress = useRef<CreateChannelProgress>({ topic: false, slowMode: false });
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
    progress.current = { topic: false, slowMode: false };
    dispatch({ kind: "open", categoryId: initialCategoryId });
    setSettingsOpen(false);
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
      dirty={
        state.createdChannelId === null &&
        (state.name.length > 0 ||
          state.channelKind !== "text" ||
          state.icon !== null ||
          state.topic.length > 0 ||
          state.slowModeSeconds > 0 ||
          state.categoryId !== initialCategoryId ||
          state.isPrivate)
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
      onClose={() =>
        state.createdChannelId === null ? onClose() : finish(state.createdChannelId)
      }
      onSubmit={async () => {
        const attempt = await attemptCreateChannel(
          { ...state, categoryId: listedCategoryId(categories, state.categoryId) },
          spaceId,
          messages,
          canManageRoles,
          progress.current,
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
            const failure = [attempt.settingsError, attempt.categoryError]
              .filter((message): message is string => message !== null && message !== undefined)
              .join(" ");
            if (failure.length === 0) {
              if (attempt.unsynced) toast.show({ tone: "info", title: messages.createForms.channelNotSyncedToast });
              finish(attempt.channelId);
              return { ok: true };
            }
            // The steps still owed live in the section: keep it open so they can be seen and retried.
            setSettingsOpen(true);
            return { ok: false, message: failure };
          }
        }
      }}
    />
  );
}

/**
 * The create-channel dialog as `state` shows it, presentational (the dialog
 * holds the state). Once the channel exists only the category can still
 * change; the button turns into Try again, and Cancel into Skip.
 */
export function ScopedCreateChannelDialogView({
  spaceId,
  open,
  state,
  categories,
  members,
  roles,
  loading,
  nameRef,
  topicRef,
  settingsOpen = false,
  onSettingsOpenChange = () => {},
  dirty,
  onNameChange,
  onChannelTypeChange,
  onIconChange,
  onTopicChange = () => {},
  onSlowModeChange = () => {},
  onCategoryChange,
  categoryNote = false,
  onPrivateChange,
  onToggle,
  onSubmit,
  onClose,
  portal,
}: {
  spaceId: string;
  open: boolean;
  state: CreateChannelState;
  categories: readonly ScopedCategorySummary[];
  members: readonly ScopedSpaceMember[];
  roles: readonly ScopedRoleSummary[];
  loading: boolean;
  nameRef?: RefObject<HTMLInputElement | null>;
  topicRef?: RefObject<HTMLTextAreaElement | null>;
  /** The optional "Channel settings" section; closed by default. */
  settingsOpen?: boolean;
  onSettingsOpenChange?(open: boolean): void;
  dirty: boolean;
  onNameChange(name: string): void;
  onChannelTypeChange(kind: ScopedChannelKind): void;
  onIconChange(icon: string | null): void;
  onTopicChange?(topic: string): void;
  onSlowModeChange?(seconds: number): void;
  onCategoryChange(categoryId: string | null): void;
  /** The creator may not set permissions: a chosen category's permissions will not reach the new channel yet. */
  categoryNote?: boolean;
  onPrivateChange(isPrivate: boolean): void;
  onToggle(grantee: ScopedChannelGrantee, checked: boolean): void;
  onSubmit(): Promise<FormSubmitResult>;
  onClose(): void;
  /** `false`: a static specimen (markup tests), rendered in place, not modal. */
  portal?: boolean;
}) {
  const { messages } = useI18n();
  const text = messages.scopedSpaces;
  const form = messages.createForms;
  const created = state.createdChannelId !== null;
  return (
    <HubFormDialog
      open={open}
      onClose={onClose}
      title={text.createChannelDialogTitle}
      size="md"
      initialFocus={nameRef}
      dirty={dirty}
      submitLabel={created ? form.tryAgain : text.create}
      cancelLabel={created ? form.skip : undefined}
      feedback={null}
      onSubmit={onSubmit}
      portal={portal}
    >
      <ScopedCreateChannelFields
        spaceId={spaceId}
        state={state}
        categories={categories}
        members={members}
        roles={roles}
        loading={loading}
        nameRef={nameRef}
        topicRef={topicRef}
        settingsOpen={settingsOpen}
        onSettingsOpenChange={onSettingsOpenChange}
        onNameChange={onNameChange}
        onChannelTypeChange={onChannelTypeChange}
        onIconChange={onIconChange}
        onTopicChange={onTopicChange}
        onSlowModeChange={onSlowModeChange}
        onCategoryChange={onCategoryChange}
        categoryNote={categoryNote}
        onPrivateChange={onPrivateChange}
        onToggle={onToggle}
      />
    </HubFormDialog>
  );
}

/**
 * The create-channel form's fields, presentational: the channel kind as
 * choice cards, the name and the optional icon, then the optional "Channel
 * settings" disclosure with the category (only while the Space has any), the
 * topic, the slow mode and the access fields -- the private switch with its
 * picker, or for an announcement channel who writes it. Everything but the
 * category is locked once the channel exists.
 */
export function ScopedCreateChannelFields({
  spaceId,
  state,
  categories,
  members,
  roles,
  loading,
  nameRef,
  topicRef,
  settingsOpen = false,
  onSettingsOpenChange = () => {},
  onNameChange,
  onChannelTypeChange,
  onIconChange,
  onTopicChange = () => {},
  onSlowModeChange = () => {},
  onCategoryChange,
  categoryNote = false,
  onPrivateChange,
  onToggle,
}: {
  spaceId: string;
  state: CreateChannelState;
  categories: readonly ScopedCategorySummary[];
  members: readonly ScopedSpaceMember[];
  roles: readonly ScopedRoleSummary[];
  loading: boolean;
  nameRef?: RefObject<HTMLInputElement | null>;
  topicRef?: RefObject<HTMLTextAreaElement | null>;
  /** The optional "Channel settings" section; closed by default. */
  settingsOpen?: boolean;
  onSettingsOpenChange?(open: boolean): void;
  onNameChange(name: string): void;
  onChannelTypeChange(kind: ScopedChannelKind): void;
  onIconChange(icon: string | null): void;
  onTopicChange?(topic: string): void;
  onSlowModeChange?(seconds: number): void;
  onCategoryChange(categoryId: string | null): void;
  /** The creator may not set permissions: a chosen category's permissions will not reach the new channel yet. */
  categoryNote?: boolean;
  onPrivateChange(isPrivate: boolean): void;
  onToggle(grantee: ScopedChannelGrantee, checked: boolean): void;
}) {
  const { messages } = useI18n();
  const text = messages.scopedSpaces;
  const form = messages.createForms;
  const locked = state.createdChannelId !== null;
  return (
    <div data-scope="create-form" data-part="fields"
      className="hub-has-scope hub-scope-create-form hub-has-part hub-part-fields"
    >
      <div data-scope="create-channel" data-part="kinds"
        className="hub-has-scope hub-scope-create-channel hub-has-part hub-part-kinds"
      >
        <HubChoiceCards
          variant="compact"
          legend={text.channelTypeLegend}
          value={state.channelKind}
          debounceMs={0}
          disabled={locked}
          onValueChange={(value) => {
            const next = SCOPED_CHANNEL_KINDS.find((candidate) => candidate === value);
            if (next !== undefined) onChannelTypeChange(next);
          }}
          options={SCOPED_CHANNEL_KINDS.map((candidate) => ({
            value: candidate,
            label: form.channelKindLabel(candidate),
            description: form.channelKindDescription(candidate),
            preview: <ChannelKindGlyph kind={candidate} />,
          }))}
        />
      </div>
      <HubField label={text.channelNameLabel} error={state.nameError} messageLines={1} required>
        <HubTextField
          ref={nameRef}
          value={state.name}
          maxLength={CHANNEL_NAME_MAX_BYTES}
          disabled={locked}
          onChange={(event) => onNameChange(event.target.value)}
        />
      </HubField>
      <HubField
        label={form.channelIconLabel}
        messageLines={1}
      >
        <ScopedIconField
          value={state.icon}
          onValueChange={onIconChange}
          disabled={locked}
          words={{
            none: form.channelIconNone,
            choose: form.channelIconChoose,
            change: form.channelIconChange,
            remove: form.channelIconRemove,
            missing: form.channelIconMissing,
          }}
        />
      </HubField>
      <ScopedCreateChannelSettings
        spaceId={spaceId}
        state={state}
        categories={categories}
        members={members}
        roles={roles}
        loading={loading}
        topicRef={topicRef}
        settingsOpen={settingsOpen}
        onSettingsOpenChange={onSettingsOpenChange}
        onTopicChange={onTopicChange}
        onSlowModeChange={onSlowModeChange}
        onCategoryChange={onCategoryChange}
        categoryNote={categoryNote}
        onPrivateChange={onPrivateChange}
        onToggle={onToggle}
      />
    </div>
  );
}

/** The glyph on a kind's choice card: the sign the channel's row wears in the list. */
function ChannelKindGlyph({ kind }: { kind: ScopedChannelKind }) {
  switch (kind) {
    case "text":
      return <Hash aria-hidden="true" size={20} />;
    case "voice":
      return <Volume2 aria-hidden="true" size={20} />;
    case "announcement":
      return <Megaphone aria-hidden="true" size={20} />;
    case "app":
      return <Blocks aria-hidden="true" size={20} />;
    case "forum":
      return <MessagesSquare aria-hidden="true" size={20} />;
  }
}
