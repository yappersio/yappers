import { useEffect, useRef, useState, type FormEvent } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import { toast } from "../../shared/ui/overlay/toast";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubField } from "../../shared/ui/primitive/HubField";
import { HubTextField } from "../../shared/ui/primitive/HubTextField";

import { SPACE_NAME_MAX_BYTES, spaceNameError } from "./scopedCreateSpaceFlow";
import { renameScopedSpaceAction } from "./scopedSpaceManageActions";
import { scopedSpaceQueryStore } from "./scopedSpaceQueryStore";

/**
 * The Space's name in Space settings (test round 1, T29a), for an account
 * that holds `manage_space`: the current name in a field, and Save, which
 * stays off until the name differs and fits the wire. A rename made
 * elsewhere meanwhile shows in the field as long as nothing was typed here.
 * Save waits for the backend before it says the name is saved; a refusal (the
 * permission was taken, the Space is gone) shows on the field.
 */
export function ScopedSpaceNameField({ spaceId, spaceName, variant = "row" }: {
  spaceId: string;
  spaceName: string;
  /** `title`: the Space header's inline title (its label hidden, set large); `row`: a settings row. */
  variant?: "row" | "title";
}) {
  const { messages } = useI18n();
  const text = messages.scopedSpaces;
  const manage = messages.spaceManage;
  const [value, setValue] = useState(spaceName);
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const shown = useRef(spaceName);
  const mounted = useRef(true);

  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);

  useEffect(() => {
    setValue((current) => (current === shown.current ? spaceName : current));
    shown.current = spaceName;
  }, [spaceName]);

  const changed = value.trim() !== spaceName;

  async function save(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (saving || !changed) return;
    const invalid = spaceNameError(value, messages);
    if (invalid !== null) {
      setError(invalid);
      return;
    }
    const name = value.trim();
    setSaving(true);
    setError(null);
    const result = await renameScopedSpaceAction(scopedSpaceQueryStore, spaceId, name);
    if (!mounted.current) return;
    setSaving(false);
    if (!result.ok) {
      setError(manage.errorMessage(result.errorCode));
      return;
    }
    setValue(name);
    // A success is a toast, never a line beside the field (#23).
    toast.show({ tone: "positive", title: manage.spaceNameSaved, dedupeKey: `space-name:${spaceId}`, owner: "space-settings" });
  }

  return (
    <form noValidate data-scope="space-name" data-part="root" data-variant={variant === "title" ? "title" : undefined} onSubmit={(event) => void save(event)}
      className="hub-has-scope hub-scope-space-name hub-has-part hub-part-root"
    >
      <HubField label={text.spaceNameLabel} labelHidden={variant === "title"} error={error} messageLines={1}>
        <HubTextField
          value={value}
          maxLength={SPACE_NAME_MAX_BYTES}
          disabled={saving}
          onChange={(event) => {
            setValue(event.target.value);
            setError(null);
          }}
        />
      </HubField>
      <span data-scope="space-name" data-part="actions"
        className="hub-has-scope hub-scope-space-name hub-has-part hub-part-actions"
      >
        <HubButton type="submit" variant="secondary" size="sm" state={Boolean(saving) ? "busy" : "idle"} disabled={!changed}>
          {manage.spaceNameSave}
        </HubButton>
      </span>
    </form>
  );
}
