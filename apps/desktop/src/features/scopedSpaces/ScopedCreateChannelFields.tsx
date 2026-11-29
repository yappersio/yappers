import { Blocks, Hash, Megaphone, MessagesSquare, Volume2 } from "lucide-react";
import { useRef, type RefObject } from "react";

import type { ScopedChannelGrantee } from "../../bridge/scopedChannelAccessBridge";
import type { ScopedRoleSummary } from "../../bridge/scopedRolesBridge";
import type { ScopedCategorySummary, ScopedSpaceMember } from "../../bridge/scopedSpacesBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { HubChoiceCards } from "../../shared/ui/primitive/HubChoiceCards";
import { HubField } from "../../shared/ui/primitive/HubField";
import { HubTextField } from "../../shared/ui/primitive/HubTextField";
import { YappPicker } from "../webxdc/YappPicker";
import type { YappPick } from "../webxdc/useYappPicker";

import { ScopedCreateChannelSettings } from "./ScopedCreateChannelSettings";
import { ScopedIconField } from "./ScopedIconField";
import {
  CHANNEL_NAME_MAX_BYTES,
  SCOPED_CHANNEL_KINDS,
  type CreateChannelState,
  type ScopedChannelKind,
} from "./scopedCreateChannelFlow";
import { useSmoothBlockSize, type AppPickerPhase } from "./scopedCreateChannelMotion";

/**
 * The create-channel form's fields, presentational: the channel kind as
 * choice cards, the name and the optional icon, then the optional "Channel
 * settings" disclosure with the category (only while the Space has any), the
 * topic, the slow mode and the access fields -- the private switch with its
 * picker, or for an announcement channel who writes it. An app room also
 * offers the Yapp picker between the name and the icon. Everything but the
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
  canInstallApps = false,
  appPick = null,
  appPhase = "gone",
  wide = false,
  onNameChange,
  onChannelTypeChange,
  onIconChange,
  onTopicChange = () => {},
  onSlowModeChange = () => {},
  onCategoryChange,
  categoryNote = false,
  onPrivateChange,
  onToggle,
  onAppPick = () => {},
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
  /** The local account holds `install_app`: the app room's two-column Yapp picker shows. */
  canInstallApps?: boolean;
  /** The Yapp chosen for an app room, or none yet. */
  appPick?: YappPick | null;
  /** The app picker's fade phase; `leaving` keeps it mounted while it fades. */
  appPhase?: AppPickerPhase;
  /** The dialog is in its wide app layout, including while the picker fades out. */
  wide?: boolean;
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
  onAppPick?(pick: YappPick): void;
}) {
  const { messages } = useI18n();
  const text = messages.scopedSpaces;
  const form = messages.createForms;
  const locked = state.createdChannelId !== null;
  const root = useRef<HTMLDivElement>(null);
  const content = useRef<HTMLDivElement>(null);
  // Entering -> visible does not change the content; leaving -> gone removes it and collapses.
  const appContent = appPhase === "gone" ? "off" : "on";
  useSmoothBlockSize(
    root,
    content,
    `${state.channelKind}:${appContent}:${canInstallApps}:${settingsOpen}:${state.nameError ?? ""}:${state.topicError ?? ""}:${appPick?.key ?? ""}`,
  );
  return (
    <div ref={root} data-scope="create-form" data-part="fields" data-channel-kind={state.channelKind}
      data-app-picker={appPhase} data-wide={wide ? "" : undefined}
      className="hub-has-scope hub-scope-create-form hub-has-part hub-part-fields"
    >
      <div ref={content} data-scope="create-form" data-part="fields-inner"
        className="hub-has-scope hub-scope-create-form hub-has-part hub-part-fields-inner"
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
      {canInstallApps && appPhase !== "gone" && (
        <div data-scope="create-channel" data-part="app" data-state={appPhase}
          aria-hidden={appPhase === "leaving" ? true : undefined}
          inert={appPhase === "leaving" ? true : undefined}
          className="hub-has-scope hub-scope-create-channel hub-has-part hub-part-app"
        >
          <YappPicker
            selected={appPick}
            onPick={onAppPick}
            busy={locked || appPhase === "leaving"}
            columns
            addLabel={messages.webxdc.pickerUse}
          />
          {state.channelKind === "app" && appPick === null && (
            <p data-type="caption" data-scope="create-channel" data-part="app-hint"
              className="hub-has-scope hub-scope-create-channel hub-has-part hub-part-app-hint"
            >
              {form.roomAppPickFirst}
            </p>
          )}
        </div>
      )}
      {state.channelKind === "app" && !canInstallApps && (
        <p data-type="caption" data-scope="create-channel" data-part="app-hint"
          className="hub-has-scope hub-scope-create-channel hub-has-part hub-part-app-hint"
        >
          {form.roomAppInstallerOnly}
        </p>
      )}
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
