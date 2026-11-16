// #197: the cover popover's rows. A Space's pinned relays keep their pinned order; a relay
// this device uses shows the live state it already knows, and every other relay is address
// only (no "unknown" filler). Pure: the bridge's answer is reduced here, never fetched.
import type {
  ScopedSpaceRelayConnection,
  ScopedSpaceRelayStatus,
} from "../../bridge/scopedRelayBridge";

export type SpaceRelayRow =
  | { kind: "address"; address: string }
  | {
      kind: "state";
      address: string;
      connection: ScopedSpaceRelayConnection;
      latencyMs: number | null;
    };

/** The popover's rows for `relays` as `statuses` answers them; a missing or untrusted status is address only. */
export function spaceRelayRows(
  relays: readonly string[],
  statuses: readonly ScopedSpaceRelayStatus[] | null,
): SpaceRelayRow[] {
  const byUrl = new Map<string, ScopedSpaceRelayStatus>();
  for (const status of statuses ?? []) byUrl.set(status.url, status);
  return relays.map((address) => {
    const status = byUrl.get(address);
    if (status === undefined || !status.trusted || status.connection === null) {
      return { kind: "address", address };
    }
    return { kind: "state", address, connection: status.connection, latencyMs: status.latencyMs };
  });
}

/** The status dot's tone: a connected relay is positive, one on its way busy, a failed one a warning. */
export function spaceRelayTone(connection: ScopedSpaceRelayConnection): "positive" | "busy" | "warning" {
  switch (connection) {
    case "connected":
      return "positive";
    case "connecting":
      return "busy";
    case "unreachable":
      return "warning";
  }
}
