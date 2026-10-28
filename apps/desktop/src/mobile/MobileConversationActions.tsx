import type { ReactNode } from "react";

import { HubListRow } from "../shared/ui/primitive/HubListRow";
import { MobileHeaderActions } from "./MobileHeaderActions";
import "./MobileMessages.css";

export function MobileConversationActions({ actions }: { actions: readonly {
  id: string; label: string; icon: ReactNode; danger?: boolean; disabled?: boolean;
  run(trigger: HTMLElement): void;
}[] }) {
  return <MobileHeaderActions className="mobile-conversation-actions">
    {actions.map(({ id, label, icon, danger, disabled, run }) => (
      <button key={id} type="button" data-tone={danger ? "danger" : undefined}
        disabled={disabled} data-conversation-action={id}
        onClick={(event) => run(event.currentTarget)}>
        <HubListRow icon={icon} label={label} />
      </button>
    ))}
  </MobileHeaderActions>;
}
