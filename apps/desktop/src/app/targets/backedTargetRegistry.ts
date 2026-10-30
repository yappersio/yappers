export const backedRouteTargets = [
  { kind: "home", path: "/home", placement: "anchored" },
  { kind: "people", path: "/people", placement: "anchored" },
  { kind: "messages", path: "/messages", placement: "entity" },
  { kind: "workspaces", path: "/workspaces", placement: "anchored" },
  { kind: "spaces", path: "/spaces", placement: "entity" },
  { kind: "devices", path: "/devices", placement: "entity" },
  { kind: "activity", path: "/settings/diagnostics/delivery", placement: "anchored" },
  { kind: "settings", path: "/settings", placement: "anchored" },
] as const;

export const backedUtilityTargets = [
  { kind: "network-activity", slot: "inspector" },
] as const;

export type BackedRouteKind = (typeof backedRouteTargets)[number]["kind"];

export function backedRoutePath(kind: BackedRouteKind): string {
  const target = backedRouteTargets.find((candidate) => candidate.kind === kind);
  if (target === undefined) {
    throw new Error(`Unsupported backed target: ${kind}`);
  }
  return target.path;
}

export function backedRouteKind(pathname: string): BackedRouteKind | null {
  const normalized =
    pathname.length > 1 && pathname.endsWith("/")
      ? pathname.slice(0, -1)
      : pathname;
  return (
    backedRouteTargets.find(
      (target) =>
        target.path === normalized ||
        (target.kind === "messages" &&
          normalized.startsWith(`${target.path}/`)) ||
        (target.kind === "workspaces" && normalized.startsWith(`${target.path}/`)) ||
        (target.kind === "spaces" &&
          normalized.startsWith(`${target.path}/`)) ||
        (target.kind === "settings" &&
          normalized.startsWith(`${target.path}/`)),
    )?.kind ?? null
  );
}
