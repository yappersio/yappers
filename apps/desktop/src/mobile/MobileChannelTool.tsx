import type { ReactNode } from "react";
import { isMobileRuntime } from "../shared/platform/mobileRuntime";
import { HubButton, HubIconButton, type HubButtonShortcut } from "../shared/ui/primitive/HubButton";

/** Mobile details use real visible labels, rather than icon-button decoration pseudo-elements. */
export function MobileChannelTool({ label, icon, iconAlt, pressed, shortcut, ariaExpanded, ariaControls, onClick }: {
  label: string; icon: ReactNode; iconAlt?: ReactNode; pressed?: boolean; shortcut?: HubButtonShortcut;
  ariaExpanded?: boolean; ariaControls?: string; onClick(): void;
}) {
  return isMobileRuntime()
    ? <HubButton variant="ghost" icon={pressed && iconAlt ? iconAlt : icon} pressed={pressed}
        aria-expanded={ariaExpanded} aria-controls={ariaControls} onClick={onClick}>{label}</HubButton>
    : <HubIconButton label={label} size="md" icon={icon} iconAlt={iconAlt} pressed={pressed} shortcut={shortcut}
        aria-expanded={ariaExpanded} aria-controls={ariaControls} onClick={onClick} />;
}
