import { BarBuildingsContext, useBarBuildings } from "./barBuildings";
import type { ScopedSpaceSummary } from "../../../../bridge/scopedSpacesBridge";
import type { ReactNode } from "react";

/** Publishes the bar's building assignment to the Space surfaces the phone shell wraps. */
export function SpaceBuildingsProvider({ accountId, spaces, children }: {
  accountId: string;
  spaces: readonly ScopedSpaceSummary[];
  children: ReactNode;
}) {
  const buildings = useBarBuildings(accountId, spaces);
  return <BarBuildingsContext.Provider value={buildings}>{children}</BarBuildingsContext.Provider>;
}
