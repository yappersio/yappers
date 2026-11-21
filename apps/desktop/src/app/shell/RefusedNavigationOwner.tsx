// Offers a refused top-level navigation (`bridge/refusedNavigationBridge.ts`) the way every link
// is offered: through the confirmed link opener, which asks before the system browser opens it.

import { useEffect } from "react";

import { listenForRefusedNavigation } from "../../bridge/refusedNavigationBridge";
import { useLinkOpener } from "../../features/messageBody/linkOpen";

export function RefusedNavigationOwner({ accountId }: { accountId: string }) {
  const openLink = useLinkOpener(accountId);
  useEffect(() => {
    let disposed = false;
    let stop: (() => void) | null = null;
    listenForRefusedNavigation((url) => void openLink(url)).then(
      (unlisten) => {
        if (disposed) unlisten();
        else stop = unlisten;
      },
      // No native side (preview, tests): nothing is ever refused.
      () => undefined,
    );
    return () => {
      disposed = true;
      stop?.();
    };
  }, [openLink]);
  return null;
}
