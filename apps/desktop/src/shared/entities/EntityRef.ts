export type PersistedEntityRef =
  | { kind: "contact"; accountId: string }
  | { kind: "space"; spaceId: string }
  | {
      kind: "device";
      deviceId: string;
      deviceGeneration: number;
    };

export function entityRefKey(ref: PersistedEntityRef): string {
  switch (ref.kind) {
    case "contact":
      return `contact:${ref.accountId}`;
    case "space":
      return `space:${ref.spaceId}`;
    case "device":
      return `device:${ref.deviceId}:${ref.deviceGeneration}`;
  }
}

export function sameEntityRef(
  left: PersistedEntityRef,
  right: PersistedEntityRef,
): boolean {
  return entityRefKey(left) === entityRefKey(right);
}
