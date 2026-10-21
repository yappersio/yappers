import { forwardRef, useState, type ClipboardEvent } from "react";
import { Eye, EyeOff } from "lucide-react";

import { HubIconButton } from "./HubButton";
import { HubTextFieldChrome, type HubTextFieldChromeProps } from "./HubTextField";

export interface HubSecretFieldProps extends Omit<HubTextFieldChromeProps, "scope" | "type" | "trailing"> {
  /** Controlled reveal state; omit to let the field manage it internally. */
  revealed?: boolean;
  onRevealedChange?(revealed: boolean): void;
  /** The reveal toggle's one constant label ("Show words"; design-system 6.8: a toggle's label never switches to "Hide"). */
  revealLabel: string;
  /** A grouped secret form may own one shared reveal control. Masking and clipboard guards stay here. */
  revealControl?: boolean;
}

/**
 * For seed words and admin words (design-system 6.12): `type="password"`
 * while hidden and `type="text"` only while the user has revealed it -- a
 * CSS-masked text input would stay a plain text field for Windows UI
 * Automation and the IME, so the real password input scope is the only
 * defence Chromium gives. Copy and cut are refused on the input itself; the
 * text-editing context menu's own refusal for secret fields is
 * `desktopContextMenuModel`'s job, unchanged.
 */
export const HubSecretField = forwardRef<HTMLInputElement, HubSecretFieldProps>(function HubSecretField(
  { revealed: revealedProp, onRevealedChange, revealLabel, revealControl = true, onCopy, onCut, ...props },
  ref,
) {
  const [internalRevealed, setInternalRevealed] = useState(false);
  const revealed = revealedProp ?? internalRevealed;

  const toggleRevealed = () => {
    const next = !revealed;
    if (revealedProp === undefined) setInternalRevealed(next);
    onRevealedChange?.(next);
  };
  const blockClipboard = (event: ClipboardEvent<HTMLInputElement>) => event.preventDefault();

  return (
    <HubTextFieldChrome
      ref={ref}
      scope="secret-field"
      type={revealed ? "text" : "password"}
      onCopy={(event) => {
        blockClipboard(event);
        onCopy?.(event);
      }}
      onCut={(event) => {
        blockClipboard(event);
        onCut?.(event);
      }}
      trailing={
        // A plain span carries the "reveal" part hook; HubIconButton's own
        // anatomy (data-scope="icon-button") stays intact for its own skin
        // rules, and `[data-scope="secret-field"] [data-part="reveal"]`
        // still reaches this exact button for the ones that need to.
        revealControl ? <span data-scope="secret-field" data-part="reveal"
          className="hub-has-scope hub-scope-secret-field hub-has-part hub-part-reveal"
        >
          <HubIconButton
            label={revealLabel}
            pressed={revealed}
            size="sm"
            // A pointer reveal keeps the caret in the input; the button stays
            // in the tab order for keyboard users (design-system 6.12).
            onPointerDown={(event) => event.preventDefault()}
            onClick={toggleRevealed}
          >
            {revealed ? <EyeOff aria-hidden="true" size={16} /> : <Eye aria-hidden="true" size={16} />}
          </HubIconButton>
        </span> : undefined
      }
      {...props}
    />
  );
});
