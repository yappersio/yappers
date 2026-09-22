import { useEffect, useRef, useState, type FormEvent } from "react";

import type { ScopedCategorySummary, ScopedChannelSummary } from "../../bridge/scopedSpacesBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubField } from "../../shared/ui/primitive/HubField";

import {
  archiveScopedCategoryAction,
  createScopedCategoryAction,
  renameScopedCategoryAction,
} from "./scopedCategoryActions";
import { scopedSpaceQueryStore } from "./scopedSpaceQueryStore";

/** Create, rename and archive categories (ADR 0055 plan slice S7b2c, brief item 5), a native `<dialog>` like `ScopedNameDialog.tsx`. Opened from the owner-only `ScopedSpaceSettingsPanel`. */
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
  const dialogRef = useRef<HTMLDialogElement>(null);
  const [newName, setNewName] = useState("");
  const [creating, setCreating] = useState(false);
  const [createError, setCreateError] = useState<string | null>(null);

  useEffect(() => {
    const dialog = dialogRef.current;
    if (dialog === null) return;
    if (open && !dialog.open) dialog.showModal();
    if (!open && dialog.open) dialog.close();
  }, [open]);

  useEffect(() => {
    const dialog = dialogRef.current;
    if (dialog === null) return;
    function handleClose() {
      setNewName("");
      setCreating(false);
      setCreateError(null);
      onClose();
    }
    dialog.addEventListener("close", handleClose);
    return () => dialog.removeEventListener("close", handleClose);
  }, [onClose]);

  async function handleCreate(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const trimmed = newName.trim();
    if (trimmed.length === 0) {
      setCreateError(messages.scopedSpaces.categoryNameRequired);
      return;
    }
    setCreating(true);
    setCreateError(null);
    const result = await createScopedCategoryAction(scopedSpaceQueryStore, spaceId, trimmed);
    setCreating(false);
    if (!result.ok) {
      setCreateError(messages.scopedSpaces.errorMessage(result.errorCode));
      return;
    }
    setNewName("");
  }

  return (
    <dialog
      ref={dialogRef}
      className="scoped-name-dialog scoped-category-manager-dialog"
      aria-labelledby="scoped-category-manager-title"
    >
      <h2 id="scoped-category-manager-title">{messages.scopedSpaces.manageCategoriesTitle}</h2>

      <form onSubmit={(event) => void handleCreate(event)}>
        <HubField label={messages.scopedSpaces.newCategoryNameLabel} error={createError}>
          <input
            type="text"
            value={newName}
            disabled={creating}
            maxLength={200}
            autoFocus
            onChange={(event) => setNewName(event.target.value)}
          />
        </HubField>
        <HubButton type="submit" variant="secondary" size="compact" busy={creating}>
          {creating ? messages.scopedSpaces.creating : messages.scopedSpaces.createCategory}
        </HubButton>
      </form>

      {categories.length === 0 ? (
        <p className="scoped-category-manager-empty">{messages.scopedSpaces.categoriesEmpty}</p>
      ) : (
        <ul className="scoped-category-manager-list">
          {categories.map((category) => (
            <ScopedCategoryRow
              key={category.categoryId}
              spaceId={spaceId}
              category={category}
              channelCount={
                channels.filter((channel) => channel.categoryId === category.categoryId).length
              }
            />
          ))}
        </ul>
      )}

      <div className="scoped-name-dialog-actions">
        <HubButton type="button" variant="quiet" onClick={() => dialogRef.current?.close()}>
          {messages.scopedSpaces.close}
        </HubButton>
      </div>
    </dialog>
  );
}

function ScopedCategoryRow({
  spaceId,
  category,
  channelCount,
}: {
  spaceId: string;
  category: ScopedCategorySummary;
  channelCount: number;
}) {
  const { messages } = useI18n();
  const [renaming, setRenaming] = useState(false);
  const [name, setName] = useState(category.name);
  const [busy, setBusy] = useState(false);
  const [errorCode, setErrorCode] = useState<string | null>(null);

  useEffect(() => {
    setName(category.name);
  }, [category.name]);

  async function saveRename() {
    const trimmed = name.trim();
    if (trimmed.length === 0 || trimmed === category.name) {
      setRenaming(false);
      setName(category.name);
      return;
    }
    setBusy(true);
    setErrorCode(null);
    const result = await renameScopedCategoryAction(
      scopedSpaceQueryStore,
      spaceId,
      category.categoryId,
      trimmed,
    );
    setBusy(false);
    if (!result.ok) {
      setErrorCode(result.errorCode);
      return;
    }
    setRenaming(false);
  }

  async function archive() {
    setBusy(true);
    setErrorCode(null);
    const result = await archiveScopedCategoryAction(scopedSpaceQueryStore, spaceId, category.categoryId);
    setBusy(false);
    if (!result.ok) setErrorCode(result.errorCode);
  }

  return (
    <li className="scoped-category-manager-row">
      <div className="scoped-category-manager-row-main">
        {renaming ? (
          <>
            <input
              type="text"
              value={name}
              disabled={busy}
              maxLength={200}
              aria-label={messages.scopedSpaces.renameCategoryLabel(category.name)}
              onChange={(event) => setName(event.target.value)}
            />
            <HubButton type="button" size="compact" busy={busy} onClick={() => void saveRename()}>
              {messages.scopedSpaces.saveEdit}
            </HubButton>
            <HubButton
              type="button"
              variant="quiet"
              size="compact"
              disabled={busy}
              onClick={() => {
                setRenaming(false);
                setName(category.name);
              }}
            >
              {messages.scopedSpaces.cancel}
            </HubButton>
          </>
        ) : (
          <>
            <span className="scoped-category-manager-name">{category.name}</span>
            <span className="scoped-category-manager-count">
              {messages.scopedSpaces.categoryChannelCount(channelCount)}
            </span>
            <HubButton type="button" variant="quiet" size="compact" disabled={busy} onClick={() => setRenaming(true)}>
              {messages.scopedSpaces.renameCategory}
            </HubButton>
            <HubButton type="button" variant="danger" size="compact" busy={busy} onClick={() => void archive()}>
              {messages.scopedSpaces.archiveCategory}
            </HubButton>
          </>
        )}
      </div>
      {errorCode !== null && (
        <p role="alert" className="scoped-category-manager-error">
          {messages.scopedSpaces.errorMessage(errorCode)}
        </p>
      )}
    </li>
  );
}
