import {
  ChevronRight,
  Crown,
  FileDown,
  FolderTree,
  History,
  Pencil,
  ImageIcon,
  Inbox,
  LogIn,
  Music2,
  PartyPopper,
  Shield,
  ShieldAlert,
  ShieldCheck,
  Sticker,
} from "lucide-react";
import { useState, type ReactNode } from "react";

import type { ScopedPermission } from "../../bridge/scopedRolesBridge";
import type {
  ScopedCategorySummary,
  ScopedChannelSummary,
  ScopedSpaceAvatarSummary,
} from "../../bridge/scopedSpacesBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { ScopedMirrorControl } from "./ScopedMirrorControl";
import { ScopedSpaceRelayControls } from "./ScopedSpaceRelayControls";
import { HubAccordion, type HubAccordionItem } from "../../shared/ui/primitive/HubAccordion";
import { HubDialog } from "../../shared/ui/overlay/HubDialog";
import { HubPromptDialog } from "../../shared/ui/overlay/HubPromptDialog";
import { toast } from "../../shared/ui/overlay/toast";
import { spaceNameError } from "./scopedCreateSpaceFlow";
import { renameScopedSpaceAction } from "./scopedSpaceManageActions";
import { scopedSpaceQueryStore } from "./scopedSpaceQueryStore";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import "../../mobile/MobileSpaceAdmin.css";
import "../../mobile/MobileSettings.css";

import { ScopedCategoryManagerDialog } from "./ScopedCategoryManagerDialog";
import { ScopedExpressionsSettings } from "./ScopedExpressionsSettings";
import { ScopedStickerPackSettings } from "./ScopedStickerPackSettings";
import { ScopedHistoryPolicyControls } from "./ScopedHistoryPolicyControls";
import { ScopedJoinPolicyControls } from "./ScopedJoinPolicyControls";
import { ScopedJoinRequestsList } from "./ScopedJoinRequestsList";
import { ScopedModerationSection } from "./ScopedModerationSection";
import { ScopedSpaceMembersSection } from "./ScopedSpaceMembersSettings";
import { ScopedOnboardingSettings } from "./onboarding/ScopedOnboardingSettings";
import { ScopedNewMemberWaitSetting } from "./ScopedPacingSettings";
import { ScopedRolesSection } from "./ScopedRolesSection";
import { ScopedSafetySettings } from "./ScopedSafetySettings";
import { SaveSpaceTemplateDialog } from "../spaceTemplates/SaveSpaceTemplateDialog";
import { ScopedSpaceAvatarEditor } from "./ScopedSpaceAvatarEditor";
import { ScopedSpaceBannerEditor } from "./ScopedCoverSections";
import { ScopedSpaceDeleteZone } from "./ScopedSpaceDeleteZone";
import { ScopedSpaceNameField } from "./ScopedSpaceNameField";
import { SpaceBackdropDialog } from "./SpaceBackdropDialog";
import { scopedMayMirror, scopedSpaceCapabilities } from "./scopedSpaceCapabilities";
import { SpaceSoundsSection } from "../soundboard/SpaceSoundsSection";
import type { ScopedQueryEntry } from "./scopedSpaceQueryStore";

/** A page of the phone's Space settings: a section, or the Space name's own edit page. */
export type MobileSpaceSettingsPage = Exclude<SpaceSettingsSectionId, "space"> | "name";

export type SpaceSettingsSectionId =
  | "space"
  | "categories"
  | "joining"
  | "safety"
  | "onboarding"
  | "requests"
  | "history"
  | "expressions"
  | "roles"
  | "moderation"
  | "sounds"
  | "members";

/**
 * The Space settings sections an account may open, in order (pure,
 * design-system 10.5; the gating of ADR 0055 plan slices S7b2c, S35d and
 * S36b, by permission since test round 1, T29c): Categories for a
 * `manage_channels` holder, Joining, Safety (lockdown and the join rate) and History for a
 * `manage_space` holder;
 * Onboarding (the welcome new members go through) for a `manage_space` holder;
 * Join requests for an `invite` holder (the backend asks for `invite` to list,
 * approve or deny them); Roles for a `manage_roles` holder; Moderation (the
 * local log) for any moderation bit; its word filter and review queue remain
 * restricted to `moderate_messages`; Sounds (the Space's sound pack) for a
 * `manage_sounds` holder. Members (who owns the Space, and the owner's
 * transfer, S38) for everyone, and the Space section for everyone too -- the
 * Space's name and avatar for a `manage_space` holder inside it, the
 * device-local backdrop for anyone. The owner and every Admin hold all these
 * permissions.
 */
export function spaceSettingsSections(isOwner: boolean, permissions: readonly ScopedPermission[]): SpaceSettingsSectionId[] {
  const can = scopedSpaceCapabilities({ isOwner, permissions });
  const sections: SpaceSettingsSectionId[] = ["space"];
  if (can.manageChannels) sections.push("categories");
  if (can.manageSpace) sections.push("joining");
  if (can.manageSpace) sections.push("safety");
  if (can.manageSpace) sections.push("onboarding");
  if (can.invite) sections.push("requests");
  if (can.manageSpace) sections.push("history");
  // The Space's sticker pack lives here, so a `manage_expressions` holder sees it too.
  if (can.manageSpace || isOwner || permissions.includes("manage_expressions")) sections.push("expressions");
  if (can.manageRoles) sections.push("roles");
  if (can.moderationLog) sections.push("moderation");
  if (can.manageSounds) sections.push("sounds");
  sections.push("members");
  return sections;
}

/**
 * Whether Space settings has anything for the account beyond the backdrop and
 * Members everyone sees (pure): a holder of `manage_channels`, `manage_space`,
 * `invite`, `manage_roles`, `manage_sounds` or any moderation bit, the owner among them.
 * Derived from the sections themselves, so the Space menu never offers less
 * than the sections allow.
 */
export function canOpenSpaceSettings(
  isOwner: boolean,
  permissions: readonly ScopedPermission[],
): boolean {
  const beyondEveryone = (id: SpaceSettingsSectionId) => id !== "space" && id !== "members";
  return spaceSettingsSections(isOwner, permissions).some(beyondEveryone);
}

const SECTION_ICONS: Record<SpaceSettingsSectionId, ReactNode> = {
  space: <ImageIcon aria-hidden="true" size={16} />,
  categories: <FolderTree aria-hidden="true" size={16} />,
  joining: <LogIn aria-hidden="true" size={16} />,
  safety: <Shield aria-hidden="true" size={16} />,
  onboarding: <PartyPopper aria-hidden="true" size={16} />,
  requests: <Inbox aria-hidden="true" size={16} />,
  history: <History aria-hidden="true" size={16} />,
  expressions: <Sticker aria-hidden="true" size={16} />,
  roles: <ShieldCheck aria-hidden="true" size={16} />,
  moderation: <ShieldAlert aria-hidden="true" size={16} />,
  sounds: <Music2 aria-hidden="true" size={16} />,
  members: <Crown aria-hidden="true" size={16} />,
};

/**
 * Space settings' sections as accordion groups (design-system 10.5), any
 * number open at once, Space open first: the name field and the avatar editor
 * for a `manage_space` holder, and the device-local backdrop; "Manage
 * categories" opening the category manager; the join policy cards and the join
 * link and the new-member wait (P-MODERATION-SCALE); the pending join
 * requests; the history switch; the roles with their dialogs; the old-message
 * prune, the word filter and its review queue (test round 1, T34b); the owner
 * and the ownership transfer. Below them, for the owner only, Delete this Space
 * (test round 1, T29a).
 */
export function ScopedSpaceSettingsSections({
  spaceId,
  spaceName,
  avatar,
  ownerAccountId,
  isOwner,
  isAdmin = false,
  permissions,
  channels,
  categories,
  requestsEntry,
  rolesEntry,
  membersEntry,
  initialSection,
  mobilePage = null,
  onMobilePage,
}: {
  spaceId: string;
  spaceName: string;
  avatar: ScopedSpaceAvatarSummary | null;
  ownerAccountId: string | null;
  isOwner: boolean;
  /** The Space summary's authoritative Admin standing. */
  isAdmin?: boolean;
  permissions: readonly ScopedPermission[];
  channels: readonly ScopedChannelSummary[];
  categories: readonly ScopedCategorySummary[];
  requestsEntry: ScopedQueryEntry | null;
  rolesEntry: ScopedQueryEntry | null;
  membersEntry: ScopedQueryEntry | null;
  /** The desktop accordion opens this section instead of the Space's own. */
  initialSection?: Exclude<SpaceSettingsSectionId, "space">;
  /** The phone's page (the panel's own state), or null for its index. */
  mobilePage?: MobileSpaceSettingsPage | null;
  onMobilePage?(page: MobileSpaceSettingsPage | null): void;
}) {
  const { messages } = useI18n();
  const text = messages.scopedSpaces;
  const admin = messages.spaceAdmin;
  const can = scopedSpaceCapabilities({ isOwner, permissions });
  const [open, setOpen] = useState<readonly string[]>([initialSection ?? "space"]);
  const [categoriesOpen, setCategoriesOpen] = useState(false);
  const [backdropOpen, setBackdropOpen] = useState(false);
  const [shortSetting, setShortSetting] = useState<"name" | "history" | "joining" | null>(null);
  const [saveTemplateOpen, setSaveTemplateOpen] = useState(false);
  const templateText = messages.spaceTemplates;

  const content: Record<SpaceSettingsSectionId, ReactNode> = {
    space: (
      <div data-scope="space-settings" data-part="section-body"
        className="hub-has-scope hub-scope-space-settings hub-has-part hub-part-section-body"
      >
        {can.manageSpace && <ScopedSpaceNameField spaceId={spaceId} spaceName={spaceName} />}
        {can.manageSpace && <ScopedSpaceAvatarEditor spaceId={spaceId} spaceName={spaceName} avatar={avatar} />}
        {can.manageSpace && <ScopedSpaceBannerEditor spaceId={spaceId} />}
        {can.manageSpace && (
          <div data-scope="space-settings" data-part="setting"
            className="hub-has-scope hub-scope-space-settings hub-has-part hub-part-setting"
          >
            <span data-scope="space-settings" data-part="setting-text"
              className="hub-has-scope hub-scope-space-settings hub-has-part hub-part-setting-text"
            >
              <b>{templateText.saveRow}</b>
              <span>{templateText.saveRowHint}</span>
            </span>
            <HubButton type="button" variant="secondary" size="sm" onClick={() => setSaveTemplateOpen(true)}>
              {templateText.saveRow}
            </HubButton>
          </div>
        )}
        {scopedMayMirror({ isOwner, permissions }) && <ScopedMirrorControl spaceId={spaceId} />}
        <ScopedSpaceRelayControls spaceId={spaceId} spaceName={spaceName} canEdit={can.manageSpace} />
        <div data-scope="space-settings" data-part="setting"
          className="hub-has-scope hub-scope-space-settings hub-has-part hub-part-setting"
        >
          <span data-scope="space-settings" data-part="setting-text"
            className="hub-has-scope hub-scope-space-settings hub-has-part hub-part-setting-text"
          >
            <b>{admin.backdropLabel}</b>
            <span>{admin.backdropHint}</span>
          </span>
          <HubButton type="button" variant="secondary" size="sm" onClick={() => setBackdropOpen(true)}>
            {text.changeBackdrop}
          </HubButton>
        </div>
      </div>
    ),
    categories: (
      <div data-scope="space-settings" data-part="section-body"
        className="hub-has-scope hub-scope-space-settings hub-has-part hub-part-section-body"
      >
        <div data-scope="space-settings" data-part="setting"
          className="hub-has-scope hub-scope-space-settings hub-has-part hub-part-setting"
        >
          <span data-scope="space-settings" data-part="setting-text"
            className="hub-has-scope hub-scope-space-settings hub-has-part hub-part-setting-text"
          >
            <span>{admin.categoriesCount(categories.length)}</span>
          </span>
          <HubButton type="button" variant="secondary" size="sm" onClick={() => setCategoriesOpen(true)}>
            {text.manageCategories}
          </HubButton>
        </div>
      </div>
    ),
    joining: (
      <>
        <ScopedJoinPolicyControls spaceId={spaceId} />
        <ScopedNewMemberWaitSetting spaceId={spaceId} />
      </>
    ),
    safety: <ScopedSafetySettings spaceId={spaceId} />,
    onboarding: <ScopedOnboardingSettings spaceId={spaceId} spaceName={spaceName} avatar={avatar} />,
    requests: <ScopedJoinRequestsList spaceId={spaceId} entry={requestsEntry} />,
    history: <ScopedHistoryPolicyControls spaceId={spaceId} isOwner={isOwner} permissions={permissions} />,
    expressions: (
      <>
        <ScopedExpressionsSettings spaceId={spaceId} />
        <ScopedStickerPackSettings
          spaceId={spaceId}
          canManageExpressions={isOwner || permissions.includes("manage_expressions")}
          canManageChannels={can.manageChannels}
        />
      </>
    ),
    roles: <ScopedRolesSection spaceId={spaceId} entry={rolesEntry} held={permissions} />,
    moderation: (
      <ScopedModerationSection
        permissions={permissions}
        spaceId={spaceId}
        spaceName={spaceName}
        channels={channels}
        membersEntry={membersEntry}
        canDeleteOthers={permissions.includes("delete_others_messages")}
        canModerateMessages={can.moderateMessages}
        canPrune={can.manageChannels && permissions.includes("delete_others_messages")}
        rolesEntry={rolesEntry}
      />
    ),
    sounds: <SpaceSoundsSection spaceId={spaceId} />,
    members: (
      <ScopedSpaceMembersSection
        spaceId={spaceId}
        spaceName={spaceName}
        ownerAccountId={ownerAccountId}
        isOwner={isOwner}
        isAdmin={isAdmin}
        permissions={permissions}
        membersEntry={membersEntry}
        rolesEntry={rolesEntry}
      />
    ),
  };

  const dialogs = (
    <>
      {can.manageChannels && (
        <ScopedCategoryManagerDialog
          spaceId={spaceId}
          categories={categories}
          channels={channels}
          open={categoriesOpen}
          onClose={() => setCategoriesOpen(false)}
        />
      )}
      <HubPromptDialog open={shortSetting === "name"} onClose={() => setShortSetting(null)}
        title={text.spaceNameLabel} fieldLabel={text.spaceNameLabel} value={spaceName}
        submitLabel={messages.spaceManage.spaceNameSave} validate={value => spaceNameError(value, messages)}
        onSubmit={async value => {
          const result = await renameScopedSpaceAction(scopedSpaceQueryStore, spaceId, value);
          if (!result.ok) return { ok: false, message: messages.spaceManage.errorMessage(result.errorCode) };
          toast.show({ tone: "positive", title: messages.spaceManage.spaceNameSaved, owner: "space-settings", dedupeKey: `space-name:${spaceId}` });
          setShortSetting(null); return { ok: true };
        }} />
      <HubDialog open={shortSetting === "history" || shortSetting === "joining"} onClose={() => setShortSetting(null)}
        title={shortSetting === "joining" ? admin.sectionTitles.joining : admin.sectionTitles.history}
        closeLabel={messages.common.close} mobilePresentation="compact" size="md">
        {shortSetting === "history" || shortSetting === "joining" ? content[shortSetting] : null}
      </HubDialog>
      <SpaceBackdropDialog spaceId={spaceId} spaceName={spaceName} open={backdropOpen} onClose={() => setBackdropOpen(false)} />
      {can.manageSpace && (
        <SaveSpaceTemplateDialog
          spaceId={spaceId}
          spaceName={spaceName}
          open={saveTemplateOpen}
          onClose={() => setSaveTemplateOpen(false)}
        />
      )}
    </>
  );

  if (isMobileRuntime()) {
    // A phone (#46): grouped rows, text left and a chevron right; every section is its own page
    // (the panel's Back), a dialog-only one (categories, backdrop) opens full screen; the Space's
    // mirror stays on desktop (a phone cannot serve while in the background); delete comes last.
    if (mobilePage === "name") {
      return <div className="space-settings-mobile-page"><ScopedSpaceNameField spaceId={spaceId} spaceName={spaceName} /></div>;
    }
    if (mobilePage !== null) {
      return <><div className="space-settings-mobile-page">{content[mobilePage]}</div>{dialogs}</>;
    }
    const row = (key: string, icon: ReactNode, label: string, onSelect: () => void, value?: string) => (
      <button key={key} type="button" data-section={key} onClick={onSelect}>
        {icon}<span>{label}</span>
        {value !== undefined && <span className="space-settings-mobile-value" dir="auto" data-user-text="">{value}</span>}
        <ChevronRight size={20} aria-hidden="true" />
      </button>
    );
    const pages = spaceSettingsSections(isOwner, permissions).filter((id): id is Exclude<SpaceSettingsSectionId, "space"> => id !== "space");
    return (
      <div className="space-settings-mobile">
        {can.manageSpace && <ScopedSpaceAvatarEditor spaceId={spaceId} spaceName={spaceName} avatar={avatar} layout="row" />}
        {can.manageSpace && <ScopedSpaceBannerEditor spaceId={spaceId} />}
        <div className="mobile-settings-index">
          <section>
            {can.manageSpace && row("name", <Pencil size={22} aria-hidden="true" />, text.spaceNameLabel, () => setShortSetting("name"), spaceName)}
            {can.manageSpace && row("template", <FileDown size={22} aria-hidden="true" />, templateText.saveRow, () => setSaveTemplateOpen(true))}
            {row("backdrop", SECTION_ICONS.space, admin.backdropLabel, () => setBackdropOpen(true))}
            <ScopedSpaceRelayControls spaceId={spaceId} spaceName={spaceName} canEdit={can.manageSpace} mobile />
          </section>
          <section>
            {pages.map((id) => row(id, SECTION_ICONS[id], admin.sectionTitles[id],
              () => (id === "categories" ? setCategoriesOpen(true) : id === "history" || id === "joining" ? setShortSetting(id) : onMobilePage?.(id))))}
          </section>
        </div>
        {can.deleteSpace && <ScopedSpaceDeleteZone spaceId={spaceId} spaceName={spaceName} />}
        {dialogs}
      </div>
    );
  }

  const items: HubAccordionItem[] = spaceSettingsSections(isOwner, permissions).map((id) => ({
    id,
    trigger: (
      <span data-scope="space-settings" data-part="section-trigger" data-section={id}
        className="hub-has-scope hub-scope-space-settings hub-has-part hub-part-section-trigger"
      >
        {SECTION_ICONS[id]}
        {admin.sectionTitles[id]}
      </span>
    ),
    content: content[id],
    heavy: id === "onboarding" || id === "roles" || id === "requests" || id === "moderation" || id === "sounds" || id === "members",
  }));

  return (
    <>
      <HubAccordion mode="multiple" items={items} value={open} onValueChange={setOpen} />
      {can.deleteSpace && <ScopedSpaceDeleteZone spaceId={spaceId} spaceName={spaceName} />}
      {dialogs}
    </>
  );
}
