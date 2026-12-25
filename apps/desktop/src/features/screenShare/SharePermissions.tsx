// Who may act on this device's shared screen now: the people it lets draw and the one who controls
// it, each with a Stop beside the name. It sits among the call's controls and on the folded live
// card, and only while somebody holds a permission, so taking one back is never more than two
// presses away. A permission ends by itself with the share.

import { Hand, Pencil } from "lucide-react";

import { revokeControl, revokeDraw, type Drawer, type StreamPeer } from "../../bridge/screenShareBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { anatomyProps } from "../../shared/ui/anatomy";
import { HubAvatar } from "../../shared/ui/primitive/HubAvatar";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubPopover } from "../../shared/ui/primitive/HubPopover";

import { useSharerControls } from "./controlStore";
import { useSharerDrawing } from "./drawStore";
import { peerKey } from "./streamersStore";

export interface SharePermission {
  peer: StreamPeer;
  kind: "control" | "draw";
}

/** The permissions given on this share, control first. */
export function sharePermissions(controller: StreamPeer | null, drawing: readonly Drawer[]): SharePermission[] {
  return [
    ...(controller === null ? [] : [{ peer: controller, kind: "control" as const }]),
    ...drawing.map(({ peer }) => ({ peer, kind: "draw" as const })),
  ];
}

export function SharePermissionsButton({ nameOf, size = "md" }: {
  nameOf(accountId: string): string;
  size?: "sm" | "md";
}) {
  const given = sharePermissions(useSharerControls().controller, useSharerDrawing());
  return <SharePermissionsView given={given} nameOf={nameOf} size={size} />;
}

/** The button for the permissions `given`, presentational; nothing when there are none. */
export function SharePermissionsView({ given, nameOf, size }: {
  given: readonly SharePermission[];
  nameOf(accountId: string): string;
  size: "sm" | "md";
}) {
  const { messages } = useI18n();
  const text = messages.screenShare;
  if (given.length === 0) return null;
  const Icon = given[0]!.kind === "control" ? Hand : Pencil;
  const label = `${text.permissionsTitle}: ${given.length}`;
  return (
    <HubPopover
      label={text.permissionsTitle}
      title={text.permissionsTitle}
      closeLabel={messages.common.close}
      size="sm"
      trigger={{
        render: (props) => (
          <button
            {...anatomyProps("button", {
              ...props,
              className: "hub-icon-button",
              "data-scope": "icon-button",
              "data-part": "root",
              "data-size": size,
              "data-tone": "neutral",
              "data-pressed": "",
              "data-share-part": "permissions",
              "aria-label": label,
            })}
          >
            <span data-scope="icon-button" data-part="icon" aria-hidden="true"
              className="hub-has-scope hub-scope-icon-button hub-has-part hub-part-icon">
              <Icon size={size === "sm" ? 16 : 18} />
            </span>
          </button>
        ),
      }}
      renderContent={() => <SharePermissionsList given={given} nameOf={nameOf} />}
    />
  );
}

/** The list itself: a person, what they may do, and Stop. */
export function SharePermissionsList({ given, nameOf }: {
  given: readonly SharePermission[];
  nameOf(accountId: string): string;
}) {
  const { messages } = useI18n();
  const text = messages.screenShare;
  return (
    <ul data-scope="share-viewers" data-part="list" aria-label={text.permissionsTitle}
      className="hub-has-scope hub-scope-share-viewers hub-has-part hub-part-list">
      {given.map(({ peer, kind }) => {
        const name = nameOf(peer.accountId);
        return (
          <li key={`${kind}:${peerKey(peer)}`} data-scope="share-viewers" data-part="item"
            className="hub-has-scope hub-scope-share-viewers hub-has-part hub-part-item">
            <HubAvatar seed={peer.accountId} name={name} size="sm" standalone={false} />
            <span data-scope="share-viewers" data-part="person"
              className="hub-has-scope hub-scope-share-viewers hub-has-part hub-part-person">
              <span data-truncate="" data-user-text="">{name}</span>
              <small data-type="caption">{kind === "control" ? text.permissionControl : text.permissionDraw}</small>
            </span>
            <HubButton size="sm" variant="ghost" data-share-part="revoke"
              aria-label={kind === "control" ? text.controlStopNamed(name) : text.drawStop(name)}
              onClick={() => void (kind === "control" ? revokeControl(peer) : revokeDraw(peer)).catch(() => undefined)}>
              {text.permissionStop}
            </HubButton>
          </li>
        );
      })}
    </ul>
  );
}
