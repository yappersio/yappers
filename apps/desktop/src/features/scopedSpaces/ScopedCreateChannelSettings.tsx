import type { RefObject } from "react";

import type { ScopedChannelGrantee } from "../../bridge/scopedChannelAccessBridge";
import type { ScopedRoleSummary } from "../../bridge/scopedRolesBridge";
import type { ScopedCategorySummary, ScopedSpaceMember } from "../../bridge/scopedSpacesBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { HubSelect } from "../../shared/ui/overlay/HubSelect";
import { HubDisclosure } from "../../shared/ui/primitive/HubDisclosure";
import { HubField, type HubFieldControlProps } from "../../shared/ui/primitive/HubField";
import { HubTextArea } from "../../shared/ui/primitive/HubTextArea";

import { ScopedChannelAccessFields } from "./ScopedChannelAccessFields";
import type { CreateChannelState } from "./scopedCreateChannelFlow";
import { SCOPED_SLOW_MODE_CHOICES } from "./scopedPacingModel";

/** The category select's value for "no category"; a category's own value is its 64-character id. */
const NO_CATEGORY = "none";

/**
 * The optional "Channel settings" section of the Create channel form: the
 * category (only while the Space has any), the topic, the slow mode and the
 * access fields, in one disclosure. Everything but the category is locked
 * once the channel exists, for only its move is still owed.
 */
export function ScopedCreateChannelSettings({
  spaceId,
  state,
  categories,
  members,
  roles,
  loading,
  topicRef,
  settingsOpen,
  onSettingsOpenChange,
  onTopicChange,
  onSlowModeChange,
  onCategoryChange,
  categoryNote,
  onPrivateChange,
  onToggle,
}: {
  spaceId: string;
  state: CreateChannelState;
  categories: readonly ScopedCategorySummary[];
  members: readonly ScopedSpaceMember[];
  roles: readonly ScopedRoleSummary[];
  loading: boolean;
  topicRef?: RefObject<HTMLTextAreaElement | null>;
  settingsOpen: boolean;
  onSettingsOpenChange(open: boolean): void;
  onTopicChange(topic: string): void;
  onSlowModeChange(seconds: number): void;
  onCategoryChange(categoryId: string | null): void;
  /** The creator may not set permissions: a chosen category's permissions will not reach the new channel yet. */
  categoryNote: boolean;
  onPrivateChange(isPrivate: boolean): void;
  onToggle(grantee: ScopedChannelGrantee, checked: boolean): void;
}) {
  const { messages } = useI18n();
  const text = messages.scopedSpaces;
  const manage = messages.spaceManage;
  const form = messages.createForms;
  const locked = state.createdChannelId !== null;
  return (
    <HubDisclosure
      open={settingsOpen}
      onOpenChange={onSettingsOpenChange}
      trigger={form.channelSettingsTitle}
    >
      <div data-scope="create-form" data-part="settings"
        className="hub-has-scope hub-scope-create-form hub-has-part hub-part-settings"
      >
        <p data-scope="create-form" data-part="settings-hint" data-type="caption"
          className="hub-has-scope hub-scope-create-form hub-has-part hub-part-settings-hint"
        >
          {form.channelSettingsHint}
        </p>
        {categories.length > 0 && (
          <HubField
            label={form.categoryLabel}
            description={categoryNote && state.categoryId !== null ? form.categoryNotSyncedNote : undefined}
            messageLines={categoryNote && state.categoryId !== null ? 2 : 1}
          >
            <ScopedCategorySelect
              categories={categories}
              categoryId={state.categoryId}
              onChange={onCategoryChange}
            />
          </HubField>
        )}
        <HubField
          label={manage.channelTopicLabel}
          description={manage.channelTopicHint}
          error={state.topicError}
          optionalLabel={form.optional}
          messageLines={1}
        >
          <HubTextArea
            ref={topicRef}
            value={state.topic}
            rowsMin={3}
            rowsMax={8}
            disabled={locked}
            onChange={(event) => onTopicChange(event.target.value)}
          />
        </HubField>
        <HubField
          label={text.slowModeLabel}
          description={text.slowModeHint}
          messageLines={1}
        >
          <ScopedSlowModeSelect
            value={state.slowModeSeconds}
            disabled={locked}
            onChange={onSlowModeChange}
          />
        </HubField>
        <ScopedChannelAccessFields
          spaceId={spaceId}
          isPrivate={state.isPrivate}
          announcement={state.channelKind === "announcement"}
          chosen={state.chosen}
          members={members}
          roles={roles}
          loading={loading}
          disabled={locked}
          onPrivateChange={onPrivateChange}
          onToggle={onToggle}
        />
      </div>
    </HubDisclosure>
  );
}

/**
 * The slow-mode select, as a `HubField`'s control: the field lends it its id
 * and its description, and the select names itself from the same words.
 */
function ScopedSlowModeSelect({
  id,
  "aria-describedby": describedBy,
  value,
  disabled,
  onChange,
}: Pick<HubFieldControlProps, "id" | "aria-describedby"> & {
  value: number;
  disabled: boolean;
  onChange(seconds: number): void;
}) {
  const { messages } = useI18n();
  const text = messages.scopedSpaces;
  return (
    <HubSelect
      id={id}
      describedBy={describedBy}
      label={text.slowModeLabel}
      labelVisibility="hidden"
      value={String(value)}
      placeholder={text.slowModeLabel}
      size="sm"
      disabled={disabled}
      onValueChange={(next) => {
        const seconds = SCOPED_SLOW_MODE_CHOICES.find((choice) => String(choice) === next);
        if (seconds !== undefined) onChange(seconds);
      }}
      options={SCOPED_SLOW_MODE_CHOICES.map((seconds) => ({
        value: String(seconds),
        label: text.slowModeChoice(seconds),
      }))}
    />
  );
}

/**
 * The category select, as a `HubField`'s control: No category, then the
 * Space's categories by name. The select names itself; the field lends it its
 * id and its description.
 */
function ScopedCategorySelect({
  id,
  "aria-describedby": describedBy,
  categories,
  categoryId,
  onChange,
}: Pick<HubFieldControlProps, "id" | "aria-describedby"> & {
  categories: readonly ScopedCategorySummary[];
  categoryId: string | null;
  onChange(categoryId: string | null): void;
}) {
  const { messages } = useI18n();
  const form = messages.createForms;
  return (
    <HubSelect
      id={id}
      describedBy={describedBy}
      label={form.categoryLabel}
      labelVisibility="hidden"
      value={categoryId ?? NO_CATEGORY}
      placeholder={form.categoryNone}
      width="match"
      onValueChange={(value) => onChange(value === NO_CATEGORY ? null : value)}
      options={[
        { value: NO_CATEGORY, label: form.categoryNone },
        ...categories.map((category) => ({
          value: category.categoryId,
          label: category.name,
          labelNode: <span data-user-text="">{category.name}</span>,
        })),
      ]}
    />
  );
}
