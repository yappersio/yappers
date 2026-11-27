import { useEffect, useRef, useState } from "react";

import { SCOPED_THREAD_TITLE_MAX } from "../../../bridge/scopedThreadDto";
import { useI18n } from "../../../i18n/I18nProvider";
import { HubFormDialog, type FormSubmitResult } from "../../../shared/ui/overlay/HubFormDialog";
import { HubField } from "../../../shared/ui/primitive/HubField";
import { HubTextField } from "../../../shared/ui/primitive/HubTextField";

import { validThreadTitle } from "./threadModel";

/**
 * The thread name dialog (create and rename): one field, prefilled (a new thread takes the first
 * line of its message), at most 100 characters. `onSubmit` receives the trimmed title; the dialog
 * stays open on a refusal, and its owner closes it once the change is made.
 */
export function ScopedThreadNameDialog({
  open,
  mode,
  initialTitle,
  onSubmit,
  onClose,
}: {
  open: boolean;
  mode: "create" | "rename";
  initialTitle: string;
  onSubmit(title: string): Promise<FormSubmitResult>;
  onClose(): void;
}) {
  const { messages } = useI18n();
  const text = messages.threads;
  const [title, setTitle] = useState(initialTitle);
  const [error, setError] = useState<string | null>(null);
  const inputRef = useRef<HTMLInputElement>(null);

  // Each opening starts from the title it was given.
  useEffect(() => {
    if (!open) return;
    setTitle(initialTitle);
    setError(null);
  }, [initialTitle, open]);

  return (
    <HubFormDialog
      open={open}
      onClose={onClose}
      title={mode === "create" ? text.threadCreateTitle : text.threadRenameTitle}
      size="sm"
      initialFocus={inputRef}
      dirty={title !== initialTitle}
      submitLabel={mode === "create" ? text.threadCreateSubmit : text.threadRenameSubmit}
      onSubmit={() => {
        if (!validThreadTitle(title)) {
          setError(text.threadNameRequired);
          inputRef.current?.focus();
          return undefined;
        }
        return onSubmit(title.trim());
      }}
    >
      <HubField label={text.threadNameLabel} error={error} messageLines={1} required>
        <HubTextField
          ref={inputRef}
          value={title}
          maxLength={SCOPED_THREAD_TITLE_MAX}
          onChange={(event) => {
            setTitle(event.target.value);
            setError(null);
          }}
        />
      </HubField>
    </HubFormDialog>
  );
}
