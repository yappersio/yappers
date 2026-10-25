import type { ConnectionPrivacy } from "../../bridge/connectionPrivacyBridge";

/**
 * R7-4: the "Trust this Space's relay" row. It shows once the Space's relays are read and it
 * has some, for every member; its one-line hint (the Space works without it, maybe slower)
 * only while this device is in privacy mode, the one mode the choice changes.
 */
export function spaceRelayTrustRow(
  relays: readonly string[] | null,
  privacy: ConnectionPrivacy | null,
): { visible: boolean; hint: boolean } {
  const visible = relays !== null && relays.length > 0;
  return { visible, hint: visible && privacy === "private" };
}
