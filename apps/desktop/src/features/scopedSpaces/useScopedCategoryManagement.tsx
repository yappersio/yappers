// Renaming, deleting and setting the permissions of a category from its header in the channel list
// (0.0.1 test #38 and #39), for an account that holds `manage_channels` (the permissions, for one
// that also holds `manage_roles`): one owner for the list, so the headers only ask and the rename
// prompt and the permissions dialog are mounted once.
//
// Deleting confirms first, saying where the channels go: the backend archives the category and its
// channels stay, in no category. The category deleted by someone else while a question or a form is
// open closes it (the confirmation's `target`, the dialogs' `categories` check).

import { useCallback, useEffect, useState, type ReactNode } from "react";

import type { ScopedCategorySummary } from "../../bridge/scopedSpacesBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { HubPromptDialog } from "../../shared/ui/overlay/HubPromptDialog";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";

import { CATEGORY_NAME_MAX_BYTES } from "./ScopedCategoryManagerDialog";
import { ScopedCategoryPermissionsDialog } from "./ScopedCategoryPermissionsDialog";
import { archiveScopedCategoryAction, renameScopedCategoryAction } from "./scopedCategoryActions";
import { scopedChannelsKey } from "./scopedSpaceQueryRuntime";
import { scopedSpaceQueryStore } from "./scopedSpaceQueryStore";

export interface ScopedCategoryManagement {
  /** Opens the rename prompt on `category`. */
  rename(category: ScopedCategorySummary): void;
  /** Asks whether to delete `category`, and deletes it once confirmed. */
  remove(category: ScopedCategorySummary): void;
  /** Opens the category's permission rules. */
  permissions(category: ScopedCategorySummary): void;
  /** The rename prompt and the permissions dialog; render it once, beside the list. */
  dialog: ReactNode;
}

type Target = { kind: "rename" | "permissions"; category: ScopedCategorySummary; open: boolean };

export function useScopedCategoryManagement({
  accountId,
  spaceId,
  categories,
}: {
  accountId: string;
  spaceId: string;
  /** The Space's live categories, as the list has them. */
  categories: readonly ScopedCategorySummary[];
}): ScopedCategoryManagement {
  const { messages } = useI18n();
  const text = messages.scopedSpaces;
  const copy = messages.spaceManage;
  const confirm = useConfirm();
  const [target, setTarget] = useState<Target | null>(null);

  // The category was deleted meanwhile: whatever is open for it closes.
  useEffect(() => {
    if (target === null || !target.open) return;
    if (categories.some((category) => category.categoryId === target.category.categoryId)) return;
    setTarget({ ...target, open: false });
  }, [categories, target]);

  const rename = useCallback(
    (category: ScopedCategorySummary) => setTarget({ kind: "rename", category, open: true }),
    [],
  );
  const permissions = useCallback(
    (category: ScopedCategorySummary) => setTarget({ kind: "permissions", category, open: true }),
    [],
  );
  const close = useCallback(
    () => setTarget((current) => (current === null ? null : { ...current, open: false })),
    [],
  );

  const remove = useCallback(
    (category: ScopedCategorySummary) => {
      void confirm({
        title: copy.deleteCategoryTitle(category.name),
        description: copy.deleteCategoryDetail,
        confirmLabel: copy.deleteCategoryConfirm,
        tone: "danger",
        target: {
          key: `delete-category:${category.categoryId}`,
          isCurrent: () => {
            const entry = scopedSpaceQueryStore.getState().entries[scopedChannelsKey(spaceId)];
            return (
              entry?.kind !== "channels" ||
              entry.categories.some((candidate) => candidate.categoryId === category.categoryId)
            );
          },
        },
        action: async () => {
          const result = await archiveScopedCategoryAction(
            scopedSpaceQueryStore,
            spaceId,
            category.categoryId,
          );
          return result.ok
            ? { ok: true }
            : { ok: false, message: copy.errorMessage(result.errorCode) };
        },
      });
    },
    [confirm, copy, spaceId],
  );

  const dialog =
    target === null ? null : target.kind === "rename" ? (
      <HubPromptDialog
        open={target.open}
        onClose={close}
        title={messages.spaceAdmin.renameCategoryTitle}
        fieldLabel={messages.spaceAdmin.renameCategoryTitle}
        value={target.category.name}
        maxBytes={CATEGORY_NAME_MAX_BYTES}
        submitLabel={text.saveEdit}
        validate={(value) => (value.trim().length === 0 ? text.categoryNameRequired : null)}
        onSubmit={async (value) => {
          const trimmed = value.trim();
          if (trimmed === target.category.name) {
            close();
            return { ok: true };
          }
          const result = await renameScopedCategoryAction(
            scopedSpaceQueryStore,
            spaceId,
            target.category.categoryId,
            trimmed,
          );
          if (!result.ok) return { ok: false, message: text.errorMessage(result.errorCode) };
          close();
          return { ok: true };
        }}
      />
    ) : (
      <ScopedCategoryPermissionsDialog
        accountId={accountId}
        spaceId={spaceId}
        categoryId={target.category.categoryId}
        categoryName={categories.find((c) => c.categoryId === target.category.categoryId)?.name ?? target.category.name}
        open={target.open}
        onClose={close}
      />
    );

  return { rename, remove, permissions, dialog };
}
