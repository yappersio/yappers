import {
  PhoneForwarded,
  PhoneIncoming,
  PhoneMissed,
  PhoneOff,
  PhoneOutgoing,
} from "lucide-react";
import type { ReactNode } from "react";

import type { DmCallLogEntry } from "../../../bridge/dmCallsBridge";
import { useI18n } from "../../../i18n/I18nProvider";
import { formatVoiceDuration } from "../../scopedSpaces/voiceStageModel";

import { dmCallLengthSeconds, dmCallLineModel, type DmCallLineIcon } from "./dmCallModel";

const ICONS: Record<DmCallLineIcon, ReactNode> = {
  incoming: <PhoneIncoming aria-hidden="true" size={16} />,
  outgoing: <PhoneOutgoing aria-hidden="true" size={16} />,
  missed: <PhoneMissed aria-hidden="true" size={16} />,
  off: <PhoneOff aria-hidden="true" size={16} />,
  forwarded: <PhoneForwarded aria-hidden="true" size={16} />,
};

/**
 * One call in the conversation's timeline (test round 1, wave 3): a system line -- not a message,
 * so it has no author, no actions and no tick -- with the call's icon, how it went ("Missed call",
 * "Call, 12:04", "Declined") and when it ended. A call nobody took or that broke takes the
 * attention tint.
 */
export function DmCallLine({ entry, timeLabel }: { entry: DmCallLogEntry; timeLabel: string }) {
  const { messages } = useI18n();
  const model = dmCallLineModel(entry.outcome, entry.direction);
  const length = formatVoiceDuration(dmCallLengthSeconds(entry.durationMs));
  return (
    <div
      data-scope="dm-call-line"
      data-part="root"
      data-outcome={entry.outcome}
      data-direction={entry.direction}
      data-attention={model.attention ? "" : undefined}
      className="hub-has-scope hub-scope-dm-call-line hub-has-part hub-part-root"
    >
      <span data-scope="dm-call-line" data-part="icon" aria-hidden="true"
        className="hub-has-scope hub-scope-dm-call-line hub-has-part hub-part-icon"
      >
        {ICONS[model.icon]}
      </span>
      <span data-scope="dm-call-line" data-part="text" data-type="caption"
        className="hub-has-scope hub-scope-dm-call-line hub-has-part hub-part-text"
      >
        {entry.video && entry.outcome === "missed"
          ? messages.calls.missedVideoCall
          : messages.calls.callLine(entry.outcome, entry.direction, length)}
      </span>
      <time
        data-scope="dm-call-line"
        data-part="time"
        data-type="meta"
        dateTime={new Date(entry.endedAtMs).toISOString()}
        className="hub-has-scope hub-scope-dm-call-line hub-has-part hub-part-time"
      >
        {timeLabel}
      </time>
    </div>
  );
}
