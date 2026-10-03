import { anatomyProps } from "../../shared/ui/anatomy";
import { Users } from "lucide-react";

import type { StreamPeer } from "../../bridge/screenShareBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { userTextLang } from "../../shared/theme/userTextLang";
import { HubAvatar } from "../../shared/ui/primitive/HubAvatar";
import { HubPopover } from "../../shared/ui/primitive/HubPopover";

import { peerKey } from "./streamersStore";

/**
 * Who watches the share (T13, SS6; `docs/design/screen-share.md`, "What the user gets": the
 * sharer sees who is watching, relayed viewers included): a button saying how many, opening the
 * list of them by name. `nameOf` names an account the way the call names it (a Space's member, a
 * friend); a person who watches from two devices is listed once per device.
 */
export function ShareViewers({
  viewers,
  nameOf,
}: {
  viewers: readonly StreamPeer[];
  nameOf(accountId: string): string;
}) {
  const { messages } = useI18n();
  const text = messages.screenShare;
  return (
    <HubPopover
      label={text.viewersLabel}
      title={text.viewersTitle}
      closeLabel={text.viewersClose}
      size="sm"
      trigger={{
        render: (props) => (
          <button
            {...anatomyProps("button", {
...(props),
"data-scope": "share-live",
"data-part": "viewers",
"data-empty": viewers.length === 0 ? "" : undefined,
"aria-label": `${text.viewersLabel}: ${text.watchingCount(viewers.length)}`
})}
          >
            <Users size={14} aria-hidden="true" />
            <span data-truncate="">{text.watchingShort(viewers.length)}</span>
          </button>
        ),
      }}
      renderContent={() =>
        viewers.length === 0 ? (
          <p data-scope="share-viewers" data-part="empty" className="hub-has-scope hub-scope-share-viewers hub-has-part hub-part-empty">
            {text.viewersEmpty}
          </p>
        ) : (
          <ul data-scope="share-viewers" data-part="list" aria-label={text.viewersLabel} className="hub-has-scope hub-scope-share-viewers hub-has-part hub-part-list">
            {viewers.map((viewer) => {
              const name = nameOf(viewer.accountId);
              return (
                <li key={peerKey(viewer)} data-scope="share-viewers" data-part="item" className="hub-has-scope hub-scope-share-viewers hub-has-part hub-part-item">
                  <HubAvatar seed={viewer.accountId} name={name} size="sm" standalone={false} />
                  <span data-truncate="" lang={userTextLang(name)}>
                    {name}
                  </span>
                </li>
              );
            })}
          </ul>
        )
      }
    />
  );
}
