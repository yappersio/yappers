// Horizon's Space peek (design-system 4.4.1 "SpacePeek"; the mockup's
// `.peek`): what is happening in a Space before you travel there. A glass
// card 236 wide under the beacon: the Space's lens and its name in tracked
// Bahnschrift caps with its channel count, then one row per fact the app can
// prove (unread messages, this device in its voice channel, that you own it),
// and the hint at its foot ("You are here" on the current Space). Nothing is
// guessed: the concept's mentions and "Aiko is speaking" have no source yet.

import { Crown, MessageCircle, Volume2 } from "lucide-react";
import type { ReactNode } from "react";
import { useLocation } from "react-router";

import { spaceIdOfPath } from "../../../../app/shell/spaceTravel";
import { peekLeadFact } from "../../../../app/shell/syncingSpaceModel";
import { useI18n } from "../../../../i18n/I18nProvider";
import type { SpacePeekProps } from "../../../theme/decorSlots";
import { useLens } from "./useLens";

function Row({ tone, icon, children }: { tone?: "ember" | "voice"; icon: ReactNode; children: ReactNode }) {
  return (
    <li data-scope="space-peek" data-part="row" data-tone={tone}
      className="hub-has-scope hub-scope-space-peek hub-has-part hub-part-row"
    >
      {icon}
      {children}
    </li>
  );
}

export function SpacePeek({ item }: SpacePeekProps) {
  const { messages } = useI18n();
  const text = messages.experienceHorizon.peek;
  const lens = useLens(item.place);
  const { pathname } = useLocation();
  const current = spaceIdOfPath(pathname) === item.spaceId;
  const rows: ReactNode[] = [];
  if (item.unread !== null && item.unread > 0) {
    rows.push(
      <Row key="unread" tone="ember" icon={<MessageCircle size={13} aria-hidden="true" />}>
        {text.unread(item.unread)}
      </Row>,
    );
  }
  if (item.voiceLive === true) {
    rows.push(
      <Row key="voice" tone="voice" icon={<Volume2 size={13} aria-hidden="true" />}>
        {text.voiceHere}
      </Row>,
    );
  }
  if (item.owner) {
    rows.push(
      <Row key="owner" icon={<Crown size={13} aria-hidden="true" />}>
        {text.owner}
      </Row>,
    );
  }
  return (
    <div data-scope="space-peek" data-part="root"
      className="hub-has-scope hub-scope-space-peek hub-has-part hub-part-root"
    >
      <div data-scope="space-peek" data-part="head"
        className="hub-has-scope hub-scope-space-peek hub-has-part hub-part-head"
      >
        <span data-scope="space-peek" data-part="lens" aria-hidden="true"
          className="hub-has-scope hub-scope-space-peek hub-has-part hub-part-lens"
        >
          {lens !== null && <img src={lens} alt="" draggable={false} />}
        </span>
        <div>
          <p data-scope="space-peek" data-part="name" data-user-text=""
            className="hub-has-scope hub-scope-space-peek hub-has-part hub-part-name"
          >
            {item.name}
          </p>
          <p data-scope="space-peek" data-part="sub"
            className="hub-has-scope hub-scope-space-peek hub-has-part hub-part-sub"
          >
            {peekLeadFact(item, text.channels, messages.shell.spaceHeader.syncing)}
          </p>
        </div>
      </div>
      {rows.length > 0 && (
        <ul data-scope="space-peek" data-part="rows"
          className="hub-has-scope hub-scope-space-peek hub-has-part hub-part-rows"
        >
          {rows}
        </ul>
      )}
      <p data-scope="space-peek" data-part="hint"
        className="hub-has-scope hub-scope-space-peek hub-has-part hub-part-hint"
      >
        {current ? text.here : text.travel}
      </p>
    </div>
  );
}
