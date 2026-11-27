import { anatomyProps } from "../../shared/ui/anatomy";
import { Hand, PencilOff, Users } from "lucide-react";

import { revokeControl, revokeDraw, type StreamPeer } from "../../bridge/screenShareBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { HubAvatar } from "../../shared/ui/primitive/HubAvatar";
import { HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubPopover } from "../../shared/ui/primitive/HubPopover";

import { useSharerControls } from "./controlStore";
import { useSharerDrawing } from "./drawStore";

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
  compact = false,
}: {
  viewers: readonly StreamPeer[];
  nameOf(accountId: string): string;
  /** The folded live card's row: the count alone, with the accessible name still saying who. */
  compact?: boolean;
}) {
  const { messages } = useI18n();
  const text = messages.screenShare;
  const count = `${text.viewersLabel}: ${text.watchingCount(viewers.length)}`;
  const drawing = useSharerDrawing();
  const controls = useSharerControls();
  // The folded card's row keeps the count alone, with the icon carrying its meaning; the
  // expanded card is where the list opens (#208).
  if (compact) {
    return (
      <span
        data-scope="share-live"
        data-part="viewers"
        data-compact=""
        data-type="meta"
        data-numeric=""
        role="img"
        aria-label={count}
        className="hub-has-scope hub-scope-share-live hub-has-part hub-part-viewers"
      >
        <Users size="1em" aria-hidden="true" />
        <span data-truncate="">{viewers.length}</span>
      </span>
    );
  }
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
"data-type": "meta",
"data-numeric": "",
"data-empty": viewers.length === 0 ? "" : undefined,
"aria-label": count
})}
          >
            <Users size="1em" aria-hidden="true" />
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
                  <span data-truncate="" data-user-text="">
                    {name}
                  </span>
                  {drawing.some((drawer) => peerKey(drawer.peer) === peerKey(viewer)) && (
                    <HubIconButton size="sm" data-share-part="stop-drawing" label={text.drawStop(name)}
                      icon={<PencilOff size={14} />} onClick={() => void revokeDraw(viewer)} />
                  )}
                  {controls.controller !== null && peerKey(controls.controller) === peerKey(viewer) && (
                    <HubIconButton size="sm" data-share-part="stop-control"
                      label={text.controlStopNamed(name)} icon={<Hand size={14} />}
                      onClick={() => void revokeControl(viewer)} />
                  )}
                </li>
              );
            })}
          </ul>
        )
      }
    />
  );
}
