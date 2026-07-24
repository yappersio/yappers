import { X } from "lucide-react";
import { useRef } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import { GlassSurface } from "../ui/material/Surfaces";
import { HubIconButton } from "../ui/primitive/HubButton";
import { HubPortal } from "../ui/primitive/HubPortal";
import { useDismissibleLayer } from "../ui/primitive/useDismissibleLayer";
import { useUtilityStore } from "../../state/utility/utilityStore";

export function FloatingHost() {
  const floating = useUtilityStore((state) => state.floating);
  const closeFloating = useUtilityStore((state) => state.closeFloating);
  const container = useRef<HTMLElement>(null);
  const { messages } = useI18n();

  useDismissibleLayer({
    container,
    onDismiss: () => {
      if (floating.status === "open") {
        closeFloating(floating.sessionId);
      }
    },
    disabled: floating.status === "closed",
    dismissOnEscape: false,
    restoreFocus: false,
  });

  if (floating.status === "closed") return null;
  const copy =
    floating.descriptor.target.inspectorKind === "network-activity"
      ? messages.app.activityInspectorHelp
      : floating.descriptor.target.inspectorKind === "content-settings"
        ? messages.app.contentSettingsHelp
        : messages.devices.detailHelp;

  return (
    <HubPortal>
      <GlassSurface
        as="section"
        surfaceRef={container}
        material="floating"
        className="utility-child-popover"
        role="dialog"
        aria-labelledby="utility-help-title"
      >
        <div className="dialog-title-row">
          <h2 id="utility-help-title">{messages.app.utilityHelp}</h2>
          <HubIconButton
            size="compact"
            type="button"
            onClick={() => void closeFloating(floating.sessionId)}
            label={messages.app.closeUtilityHelp}
            autoFocus
          >
            <X aria-hidden="true" size={18} />
          </HubIconButton>
        </div>
        <p>{copy}</p>
      </GlassSurface>
    </HubPortal>
  );
}
