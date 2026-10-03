import { anatomyClass } from "../anatomy";
import { useRef, type ReactNode } from "react";

import { HubButton, type HubButtonSize, type HubButtonVariant } from "./HubButton";

export interface HubFileTriggerProps {
  label: ReactNode;
  icon?: ReactNode;
  variant?: HubButtonVariant;
  size?: HubButtonSize;
  disabled?: boolean;
  busy?: boolean;
  accept?: string;
  multiple?: boolean;
  /** The webview-read backend: a hidden `<input type="file">`, clicked programmatically. */
  onFiles?(files: FileList): void;
  /** The native-dialog backend (the Tauri open dialog, one of the native surfaces of D16); mutually exclusive with `onFiles`. */
  onPick?(): void;
  className?: string;
}

/**
 * design-system 6.34: the visible control is always a Hub button; the
 * native "Choose file / No file chosen" text never renders.
 */
export function HubFileTrigger({
  label,
  icon,
  variant = "secondary",
  size,
  disabled = false,
  busy = false,
  accept,
  multiple,
  onFiles,
  onPick,
  className,
}: HubFileTriggerProps) {
  const inputRef = useRef<HTMLInputElement>(null);

  const handleClick = () => {
    if (onPick !== undefined) {
      onPick();
      return;
    }
    inputRef.current?.click();
  };

  return (
    <span className={anatomyClass("file-trigger", "root", ["hub-file-trigger", className].filter(Boolean).join(" "))} data-scope="file-trigger" data-part="root">
      <HubButton variant={variant} size={size} icon={icon} disabled={disabled} busy={busy} onClick={handleClick}>
        {label}
      </HubButton>
      {onFiles !== undefined && (
        <input
          ref={inputRef}
          type="file"
          tabIndex={-1}
          aria-hidden="true"
          className="hub-visually-hidden hub-has-scope hub-scope-file-trigger hub-has-part hub-part-input"
          accept={accept}
          multiple={multiple}
          data-scope="file-trigger"
          data-part="input"
          onChange={(event) => {
            if (event.target.files !== null && event.target.files.length > 0) onFiles(event.target.files);
            event.target.value = "";
          }}
        />
      )}
    </span>
  );
}
