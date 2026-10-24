// Prompt dialog preset (design-system 7.4): one field (rename a canvas or a
// group, create a Space, name a category) inside `HubFormDialog`. The value
// is validated on submit and on every change after the first submit; the
// message sits in the field's reserved line, never a native bubble.

import { useEffect, useRef, useState } from "react";

import { clampUtf8Bytes, utf8ByteLength } from "../../format/textLimits";
import { HubField } from "../primitive/HubField";
import { HubTextField } from "../primitive/HubTextField";
import { HubFormDialog, type FormSubmitResult, type HubFormDialogProps } from "./HubFormDialog";

export interface HubPromptDialogProps extends Omit<HubFormDialogProps, "onSubmit" | "children" | "dirty"> {
  fieldLabel: string;
  /** The starting value; the field resets to it each time the dialog opens. */
  value: string;
  placeholder?: string;
  maxLength?: number;
  /** A limit in UTF-8 bytes, the wire's: typing stops at it and a counter shows the bytes used. */
  maxBytes?: number;
  /** A message when the value cannot be submitted, else null. */
  validate?(value: string): string | null;
  onSubmit(value: string): FormSubmitResult | Promise<FormSubmitResult>;
}

export function HubPromptDialog({
  fieldLabel,
  value: initialValue,
  placeholder,
  maxLength,
  maxBytes,
  validate,
  onSubmit,
  open,
  ...dialog
}: HubPromptDialogProps) {
  const [value, setValue] = useState(initialValue);
  const [attempted, setAttempted] = useState(false);
  const inputRef = useRef<HTMLInputElement | null>(null);

  useEffect(() => {
    if (!open) return;
    setValue(initialValue);
    setAttempted(false);
  }, [initialValue, open]);

  const error = attempted ? (validate?.(value) ?? null) : null;

  return (
    <HubFormDialog
      mobilePresentation="compact"
      {...dialog}
      open={open}
      initialFocus={inputRef}
      dirty={value !== initialValue}
      onSubmit={() => {
        setAttempted(true);
        if ((validate?.(value) ?? null) !== null) return;
        return onSubmit(value);
      }}
    >
      <HubField
        label={fieldLabel}
        labelHidden
        error={error}
        messageLines={error ? 1 : 0}
        counter={maxBytes === undefined ? undefined : `${utf8ByteLength(value)}/${maxBytes}`}
        className="hub-prompt-field"
      >
        <HubTextField
          ref={inputRef}
          value={value}
          placeholder={placeholder ?? fieldLabel}
          maxLength={maxLength ?? maxBytes}
          onChange={(event) =>
            setValue(maxBytes === undefined ? event.target.value : clampUtf8Bytes(event.target.value, maxBytes))
          }
        />
      </HubField>
    </HubFormDialog>
  );
}
