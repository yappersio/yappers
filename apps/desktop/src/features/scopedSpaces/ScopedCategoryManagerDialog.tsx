import { Archive, Pencil, Plus } from "lucide-react";
import { useEffect, useState, type FormEvent } from "react";

import type { ScopedCategorySummary, ScopedChannelSummary } from "../../bridge/scopedSpacesBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { clampUtf8Bytes, utf8ByteLength } from "../../shared/format/textLimits";
import { HubDialog } from "../../shared/ui/overlay/HubDialog";
import { HubPromptDialog } from "../../shared/ui/overlay/HubPromptDialog";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { HubButton, HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubField } from "../../shared/ui/primitive/HubField";
import { HubTextField } from "../../shared/ui/primitive/HubTextField";

import {
  archiveScopedCategoryAction,
  createScopedCategoryAction,
  renameScopedCategoryAction,
} from "./scopedCategoryActions";
import { scopedSpaceQueryStore } from "./scopedSpaceQueryStore";

/** A category name is at most this many UTF-8 bytes on the wire (`ROOM_CHANNEL_NAME_BYTES`). */
export const CATEGORY_NAME_MAX_BYTES = 100;

/**
 * The owner's category manager (design-system 10.5, ADR 0055 plan slice
 * S7b2c), opened from Space settings: a create form, then each category
 * with its name and channel count, Rename as a prompt and Archive behind the
 * confirmation "Archive category?". Every change waits for the backend; a
 * refusal shows in the form's or the row's reserved line.
 */
export function ScopedCategoryManagerDialog({
  spaceId,
  categories,
  channels,
  open,
  onClose,
}: {
  spaceId: string;
  categories: readonly ScopedCategorySummary[];
  channels: readonly ScopedChannelSummary[];
  open: boolean;
  onClose(): void;
}) {
  const { messages } = useI18n();
  const text = messages.scopedSpaces;
  const [newName, setNewName] = useState("");
  const [creating, setCreating] = useState(false);
  const [createError, setCreateError] = useState<string | null>(null);
  const [renaming, setRenaming] = useState<ScopedCategorySummary | null>(null);

  useEffect(() => {
    if (!open) return;
    setNewName("");
    setCreateError(null);
  }, [open]);

  async function handleCreate(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (creating) return;
    const trimmed = newName.trim();
    if (trimmed.length === 0) {
      setCreateError(text.categoryNameRequired);
      return;
    }
    setCreating(true);
    setCreateError(null);
    const result = await createScopedCategoryAction(scopedSpaceQueryStore, spaceId, trimmed);
    setCreating(false);
    if (!result.ok) {
      setCreateError(text.errorMessage(result.errorCode));
      return;
    }
    setNewName("");
  }

  return (
    <>
      <HubDialog
        open={open}
        onClose={onClose}
        title={text.manageCategoriesTitle}
        size="md"
        mobilePresentation="page"
        closeLabel={text.close}
        dismissLocked={creating}
        footer={
          <HubButton type="button" variant="secondary" onClick={onClose}>
            {text.close}
          </HubButton>
        }
      >
        <div data-scope="space-categories" data-part="root"
          className="hub-has-scope hub-scope-space-categories hub-has-part hub-part-root"
        >
          <form data-scope="space-categories" data-part="create" onSubmit={(event) => void handleCreate(event)}
            className="hub-has-scope hub-scope-space-categories hub-has-part hub-part-create"
          >
            <HubField
              label={text.newCategoryNameLabel}
              error={createError}
              counter={`${utf8ByteLength(newName)}/${CATEGORY_NAME_MAX_BYTES}`}
            >
              <HubTextField
                value={newName}
                maxLength={CATEGORY_NAME_MAX_BYTES}
                disabled={creating}
                onChange={(event) => {
                  setNewName(clampUtf8Bytes(event.target.value, CATEGORY_NAME_MAX_BYTES));
                  if (createError !== null) setCreateError(null);
                }}
              />
            </HubField>
            <HubButton type="submit" variant="secondary" state={Boolean(creating) ? "busy" : "idle"}>
              <Plus aria-hidden="true" size={14} />
              {creating ? text.creating : text.createCategory}
            </HubButton>
          </form>
          {categories.length === 0 ? (
            <p data-scope="space-categories" data-part="empty"
              className="hub-has-scope hub-scope-space-categories hub-has-part hub-part-empty"
            >
              {text.categoriesEmpty}
            </p>
          ) : (
            <ul data-scope="space-categories" data-part="list"
              className="hub-has-scope hub-scope-space-categories hub-has-part hub-part-list"
            >
              {categories.map((category) => (
                <ScopedCategoryRow
                  key={category.categoryId}
                  spaceId={spaceId}
                  category={category}
                  channelCount={channels.filter((channel) => channel.categoryId === category.categoryId).length}
                  onRename={() => setRenaming(category)}
                />
              ))}
            </ul>
          )}
        </div>
      </HubDialog>
      <HubPromptDialog
        open={renaming !== null}
        onClose={() => setRenaming(null)}
        title={messages.spaceAdmin.renameCategoryTitle}
        fieldLabel={messages.spaceAdmin.renameCategoryTitle}
        value={renaming?.name ?? ""}
        maxBytes={CATEGORY_NAME_MAX_BYTES}
        submitLabel={text.saveEdit}
        validate={(value) => (value.trim().length === 0 ? text.categoryNameRequired : null)}
        onSubmit={async (value) => {
          const target = renaming;
          const trimmed = value.trim();
          if (target === null || trimmed === target.name) {
            setRenaming(null);
            return { ok: true };
          }
          const result = await renameScopedCategoryAction(scopedSpaceQueryStore, spaceId, target.categoryId, trimmed);
          if (!result.ok) return { ok: false, message: text.errorMessage(result.errorCode) };
          setRenaming(null);
          return { ok: true };
        }}
      />
    </>
  );
}

function ScopedCategoryRow({
  spaceId,
  category,
  channelCount,
  onRename,
}: {
  spaceId: string;
  category: ScopedCategorySummary;
  channelCount: number;
  onRename(): void;
}) {
  const { messages } = useI18n();
  const text = messages.scopedSpaces;
  const admin = messages.spaceAdmin;
  const confirm = useConfirm();

  function archive() {
    void confirm({
      title: admin.archiveCategoryTitle(category.name),
      description: admin.archiveCategoryDetail,
      confirmLabel: text.archiveCategory,
      tone: "danger",
      action: async () => {
        const result = await archiveScopedCategoryAction(scopedSpaceQueryStore, spaceId, category.categoryId);
        return result.ok ? { ok: true } : { ok: false, message: text.errorMessage(result.errorCode) };
      },
    });
  }

  return (
    <li data-scope="space-categories" data-part="row"
      className="hub-has-scope hub-scope-space-categories hub-has-part hub-part-row"
    >
      <span data-scope="space-categories" data-part="name" data-user-text=""
        className="hub-has-scope hub-scope-space-categories hub-has-part hub-part-name"
      >
        {category.name}
      </span>
      <span data-scope="space-categories" data-part="count" data-numeric=""
        className="hub-has-scope hub-scope-space-categories hub-has-part hub-part-count"
      >
        {text.categoryChannelCount(channelCount)}
      </span>
      <HubIconButton
        label={admin.renameCategoryAction(category.name)}
        size="sm"
        icon={<Pencil aria-hidden="true" size={14} />}
        onClick={onRename}
      />
      <HubIconButton
        label={admin.archiveCategoryAction(category.name)}
        size="sm"
        tone="danger"
        icon={<Archive aria-hidden="true" size={14} />}
        onClick={archive}
      />
    </li>
  );
}
