// The overlay a file dragged over a conversation lights (test round 1, B4): a framed card over the
// conversation's box saying what letting go does, in the look's own dress (styles/features/
// composer-extras.css and its skin). It portals into the drag layer, takes no pointer and no focus,
// and comes and goes with the drag, so it is a fade at most (opacity only, none under reduced motion).

import { FilePlus2 } from "lucide-react";
import { createPortal } from "react-dom";
import type { CSSProperties } from "react";

import { ATTACHMENT_MAX_FILES } from "../../bridge/composerAttachmentsBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { useLayerRoot } from "../../shared/ui/overlay/useLayerRoot";

import type { DropRect } from "./useFileDrop";

export interface DropOverlayProps {
  rect: DropRect;
  /** How many files are being dragged. */
  count: number;
  /** `false`: rendered in place, not in the drag layer (galleries, markup tests). */
  portal?: boolean;
}

export function DropOverlay({ rect, count, portal = true }: DropOverlayProps) {
  const { messages } = useI18n();
  const text = messages.composer;
  const root = useLayerRoot("drag");
  const overlay = (
    <div
      data-scope="drop-overlay"
      data-part="root"
      data-static={portal ? undefined : ""}
      aria-hidden="true"
      style={
        {
          "--drop-left": `${rect.left}px`,
          "--drop-top": `${rect.top}px`,
          "--drop-width": `${rect.width}px`,
          "--drop-height": `${rect.height}px`,
        } as CSSProperties
      }
      className="hub-has-scope hub-scope-drop-overlay hub-has-part hub-part-root"
    >
      <div data-scope="drop-overlay" data-part="card"
        className="hub-has-scope hub-scope-drop-overlay hub-has-part hub-part-card"
      >
        <span data-scope="drop-overlay" data-part="icon"
          className="hub-has-scope hub-scope-drop-overlay hub-has-part hub-part-icon"
        >
          <FilePlus2 focusable={false} />
        </span>
        <p data-scope="drop-overlay" data-part="title" data-type="panel-title"
          className="hub-has-scope hub-scope-drop-overlay hub-has-part hub-part-title"
        >
          {text.dropTitle(Math.max(count, 1))}
        </p>
        <p data-scope="drop-overlay" data-part="hint" data-type="caption"
          className="hub-has-scope hub-scope-drop-overlay hub-has-part hub-part-hint"
        >
          {text.dropHint(ATTACHMENT_MAX_FILES)}
        </p>
      </div>
    </div>
  );
  if (!portal) return overlay;
  return root === null ? null : createPortal(overlay, root);
}
