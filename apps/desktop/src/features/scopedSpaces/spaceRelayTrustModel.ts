import type { ConnectionPrivacy } from "../../bridge/connectionPrivacyBridge";
import type { ScopedSpaceRelayTrust } from "../../bridge/scopedRelayBridge";

/**
 * The "Trust this Space's relay" row. It shows once the Space's relays are read and it has
 * some, for every member, on only while every relay it pins is one the user trusted. Its one
 * line under the label: that the relay changed since the user trusted it (the switch is off
 * until the user trusts the new one), else that the Space works without it but can be faster
 * with it. Trust applies in every mode, so the hint is not privacy-only.
 */
export function spaceRelayTrustRow(
  relays: readonly string[] | null,
  trust: ScopedSpaceRelayTrust,
  _privacy: ConnectionPrivacy | null,
): { visible: boolean; checked: boolean; note: "changed" | "hint" | null } {
  const visible = relays !== null && relays.length > 0;
  const note = !visible ? null : trust === "changed" ? "changed" : "hint";
  return { visible, checked: visible && trust === "trusted", note };
}
