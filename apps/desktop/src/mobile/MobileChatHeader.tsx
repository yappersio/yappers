import type { ReactNode } from "react";

import { MobileHeaderPrimary } from "./MobileHeaderPrimary";
import { MobileHeaderTool } from "./MobileHeaderTool";
import "./MobileMessages.css";

export function MobileChatHeader({ name, badge = null, subtitle, avatar, label, onOpen, calls, disabled }: {
  name: string;
  /** A mark after the name (the BOT badge of an automated account). */
  badge?: ReactNode;
  subtitle: string | null; avatar: ReactNode; label: string;
  onOpen(trigger: HTMLElement): void; calls: ReactNode; disabled?: boolean;
}) {
  return <>
    <MobileHeaderTool><div className="mobile-chat-call-tools">{calls}</div></MobileHeaderTool>
    <MobileHeaderPrimary>
      <button type="button" className="mobile-message-person" aria-label={label} disabled={disabled}
        data-chat-identity="" data-focus-origin="conversation-profile-trigger"
        onClick={(event) => onOpen(event.currentTarget)}>
        {avatar}
        <span className="mobile-message-person-copy">
          <span className="mobile-message-person-name-line">
            <span className="mobile-message-person-name" data-user-text="" dir="auto">{name}</span>
            {badge}
          </span>
          {subtitle && <span className="mobile-message-person-status" dir="auto">{subtitle}</span>}
        </span>
      </button>
    </MobileHeaderPrimary>
  </>;
}
