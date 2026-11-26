import { useEffect, useRef, useState } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubSkeleton, HubSkeletonGroup } from "../../shared/ui/primitive/HubSkeleton";
import { fetchScopedSpaceList } from "../scopedSpaces/scopedSpaceQueries";
import { scopedSpaceQueryStore, type ScopedQueryEntry } from "../scopedSpaces/scopedSpaceQueryStore";
import { scopedListPhase } from "../scopedSpaces/scopedSpaceViewModel";

/** Only a successful directory read can establish that the account has no Spaces. */
export function homeSpacesPhase(entry: ScopedQueryEntry | null, count: number) {
  const phase = scopedListPhase(entry, count);
  return phase === "empty" && entry?.status !== "ready" ? "loading" : phase;
}

export function HomeSpacesNotice({ accountId, errorCode, failed, onRetryFocus }: {
  accountId: string;
  errorCode: string | null;
  failed: boolean;
  onRetryFocus(origin: HTMLElement): void;
}) {
  const { messages } = useI18n();
  const [busy, setBusy] = useState(false);
  const generation = useRef(0);
  const pending = useRef(false);
  useEffect(() => {
    generation.current += 1;
    pending.current = false;
    setBusy(false);
    return () => { generation.current += 1; pending.current = false; };
  }, [accountId]);

  async function retry() {
    if (pending.current || scopedSpaceQueryStore.getState().accountId !== accountId) return;
    const ticket = generation.current;
    pending.current = true;
    setBusy(true);
    try {
      await fetchScopedSpaceList(scopedSpaceQueryStore);
    } finally {
      if (ticket === generation.current) {
        pending.current = false;
        setBusy(false);
      }
    }
  }

  if (!failed) {
    return (
      <HubSkeletonGroup label={messages.scopedSpaces.railLoading}>
        <HubSkeleton width="long" />
        <HubSkeleton width="medium" />
        <HubSkeleton width="long" />
      </HubSkeletonGroup>
    );
  }
  return (
    <div data-scope="home-nav" data-part="note" data-type="caption"
      className="hub-has-scope hub-scope-home-nav hub-has-part hub-part-note">
      <p role="status">{messages.scopedSpaces.errorMessage(errorCode)}</p>
      <HubButton variant="ghost" size="sm" state={Boolean(busy) ? "busy" : "idle"} disabled={busy}
        onClick={(event) => { onRetryFocus(event.currentTarget); void retry(); }}>
        {messages.common.retry}
      </HubButton>
    </div>
  );
}
