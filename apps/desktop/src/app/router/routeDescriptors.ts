export const productRoutePaths = {
  people: "/people",
  devices: "/devices",
} as const;

export type BackedProductRoute =
  | { kind: "people" }
  | { kind: "devices" };

export interface ProductLocationState {
  accountId: string;
}

export function buildProductRoute(route: BackedProductRoute): string {
  switch (route.kind) {
    case "people":
      return productRoutePaths.people;
    case "devices":
      return productRoutePaths.devices;
  }
}

export function parseBackedProductRoute(
  pathname: string,
): BackedProductRoute | null {
  const normalized =
    pathname.length > 1 && pathname.endsWith("/")
      ? pathname.slice(0, -1)
      : pathname;
  switch (normalized) {
    case productRoutePaths.people:
      return { kind: "people" };
    case productRoutePaths.devices:
      return { kind: "devices" };
    default:
      return null;
  }
}

export function productLocationState(accountId: string): ProductLocationState {
  return { accountId };
}

export function readProductLocationAccount(
  state: unknown,
): string | null {
  if (
    typeof state !== "object" ||
    state === null ||
    !("accountId" in state) ||
    typeof state.accountId !== "string"
  ) {
    return null;
  }
  return state.accountId;
}
