// #171: the small mark a Space this device mirrors carries on its dock tile and its list row.
// The tooltip is the fact; the icon follows the look through the text tokens, never a fixed
// colour. Nothing shows while the Space is not mirrored here.

import { HardDriveDownload } from "lucide-react";

import { useI18n } from "../../i18n/I18nProvider";
import { HubTooltip } from "../../shared/ui/primitive/HubTooltip";
import "./spaceMirror.css";

export function SpaceMirrorBadge({ mirrored }: { mirrored: boolean }) {
  const { messages } = useI18n();
  if (!mirrored) return null;
  const label = messages.scopedSpaces.mirrorIndicator;
  return (
    <HubTooltip kind="description" content={label} revealOnPress>
      <span data-scope="space-mirror" data-part="badge" role="img" aria-label={label} tabIndex={-1}
        onPointerDown={event => event.stopPropagation()}
        onClick={event => event.stopPropagation()}
        className="hub-has-scope hub-scope-space-mirror hub-has-part hub-part-badge">
        <HardDriveDownload size={12} aria-hidden="true" focusable={false} />
      </span>
    </HubTooltip>
  );
}
