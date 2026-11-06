import { fullFromElsewhere, listenForInvalidations, type InvalidationScope } from "../../bridge/stateEvents";
export const REPORT_PERMISSIONS = ["delete_others_messages", "kick", "ban"] as const;
export function mayReadReports(permissions: readonly string[]): boolean {
  return REPORT_PERMISSIONS.some((p) => permissions.includes(p));
}

export function reportInvalidationSpace(scope: InvalidationScope): string | null {
  return scope.kind === "spaceReports" ? scope.spaceId : null;
}
/** Calls `changed` on each invalidation that can change `space`'s reports; returns the stop. */
export function onReportChanges(account: string, space: string, changed: () => void) {
  let stop: (() => void) | undefined;
  let stopped = false;
  listenForInvalidations((event) => {
    if ((event.accountId === null || event.accountId === account)
      && (fullFromElsewhere(event) || event.scopes.some((s) => reportInvalidationSpace(s) === space))) changed();
  }).then((unlisten) => {
    if (stopped) unlisten();
    else stop = unlisten;
  }, () => {});
  return () => {
    stopped = true;
    stop?.();
  };
}
