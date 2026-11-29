import type { RefObject } from "react";

import type { ScopedChannelGrantee } from "../../bridge/scopedChannelAccessBridge";
import type { ScopedRoleSummary } from "../../bridge/scopedRolesBridge";
import type { ScopedCategorySummary, ScopedSpaceMember } from "../../bridge/scopedSpacesBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { HubFormDialog, type FormSubmitResult } from "../../shared/ui/overlay/HubFormDialog";
import type { YappPick } from "../webxdc/useYappPicker";

import { ScopedCreateChannelFields } from "./ScopedCreateChannelFields";
import type { CreateChannelState, ScopedChannelKind } from "./scopedCreateChannelFlow";
import { useAppPickerPhase } from "./scopedCreateChannelMotion";

/**
 * The create-channel dialog as `state` shows it, presentational (the dialog
 * holds the state). Once the channel exists only the category can still
 * change; the button turns into Try again, and Cancel into Skip. An app room
 * the account may install into widens to the two-column Yapp picker.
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
  canInstallApps = false,
  appPick = null,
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
  onAppPick = () => {},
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
  /** The local account holds `install_app`: the app room's two-column Yapp picker shows. */
  canInstallApps?: boolean;
  /** The Yapp chosen for an app room, or none yet. */
  appPick?: YappPick | null;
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
  onAppPick?(pick: YappPick): void;
  onSubmit(): Promise<FormSubmitResult>;
  onClose(): void;
  /** `false`: a static specimen (markup tests), rendered in place, not modal. */
  portal?: boolean;
}) {
  const { messages } = useI18n();
  const text = messages.scopedSpaces;
  const form = messages.createForms;
  const created = state.createdChannelId !== null;
  const appPhase = useAppPickerPhase(state.channelKind, canInstallApps);
  // The fields keep the wide arrangement through the picker's fade-out; the dialog width starts
  // returning while that fade runs, so the later height collapse measures its final width.
  const wideFields = canInstallApps && appPhase !== "gone";
  const wideDialog = canInstallApps && (appPhase === "entering" || appPhase === "visible");
  return (
    <HubFormDialog
      open={open}
      onClose={onClose}
      title={text.createChannelDialogTitle}
      size={wideDialog ? "lg" : "md"}
      contentProps={{
        "data-create-channel": "",
        "data-channel-kind": state.channelKind,
        "data-app-picker": appPhase,
      }}
      initialFocus={nameRef}
      dirty={dirty}
      submitLabel={created ? form.tryAgain : text.create}
      cancelLabel={created ? form.skip : undefined}
      submitDisabled={state.channelKind === "app" && canInstallApps && appPick === null}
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
        canInstallApps={canInstallApps}
        appPick={appPick}
        appPhase={appPhase}
        wide={wideFields}
        onNameChange={onNameChange}
        onChannelTypeChange={onChannelTypeChange}
        onIconChange={onIconChange}
        onTopicChange={onTopicChange}
        onSlowModeChange={onSlowModeChange}
        onCategoryChange={onCategoryChange}
        categoryNote={categoryNote}
        onPrivateChange={onPrivateChange}
        onToggle={onToggle}
        onAppPick={onAppPick}
      />
    </HubFormDialog>
  );
}
