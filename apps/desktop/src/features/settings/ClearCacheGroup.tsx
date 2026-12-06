// "Clear cache" in Settings > File sharing: the Space files of other people this device holds, how
// much room they take, and one button that removes them. Direct message files and the reader's own
// uploads are never counted nor removed. Files in use stay and the toast says how many.

import { Trash2 } from "lucide-react";
import { useEffect, useRef, useState } from "react";

import { commandErrorCode } from "../../bridge/backend";
import {
  clearContentCache,
  contentCacheUsage,
  downloadBinding,
  type ContentCacheUsage,
} from "../../bridge/downloadsBridge";
import { formatBytes } from "../../i18n/format";
import { useI18n } from "../../i18n/I18nProvider";
import { toast } from "../../shared/ui/overlay/toast";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import type { CurrentSession } from "../../state/session/currentSession";
import { SettingsGroup, SettingsRow } from "./SettingsPage";

export function ClearCacheGroup({ session, version, onCleared }: {
  session: CurrentSession;
  /** Changes when files were removed elsewhere on the page; the size is read again. */
  version: number;
  onCleared(): void;
}) {
  const { messages, localeTag } = useI18n();
  const text = messages.settings;
  const confirm = useConfirm();
  const [usage, setUsage] = useState<ContentCacheUsage | null>(null);
  const [busy, setBusy] = useState(false);
  const alive = useRef(true);
  const size = (bytes: number) => formatBytes(bytes, localeTag, messages.common.units);
  const current = () => alive.current && session.current();
  useEffect(() => {
    alive.current = true;
    return () => { alive.current = false; };
  }, []);
  useEffect(() => {
    let live = true;
    void (async () => {
      try {
        const read = await contentCacheUsage(await downloadBinding(session));
        if (live && session.current()) setUsage(read);
      } catch {
        if (live) setUsage(null);
      }
    })();
    return () => { live = false; };
  }, [session, version]);

  async function clear() {
    if (busy || usage === null) return;
    setBusy(true);
    try {
      const answer = await confirm({ title: text.cacheConfirmTitle, description: text.cacheConfirm(size(usage.removableBytes)),
        confirmLabel: text.cacheClear, tone: "danger",
        target: { key: `${session.epoch}:cache`, isCurrent: current, invalidatedMessage: text.downloadsChanged } });
      if (answer.status !== "confirmed" || !current()) return;
      const result = await clearContentCache(await downloadBinding(session));
      if (!current()) return;
      toast.show({ tone: "positive", title: text.cacheCleared(size(result.removedBytes), result.keptCount),
        ...(result.keptCount > 0 ? { description: text.cacheKeptReasons({ otherOwner: result.keptOtherOwner, mirrored: result.keptMirrored, failed: result.keptFailed }) } : {}) });
      onCleared();
    } catch (error) {
      if (current()) toast.show({ tone: "danger", title: text.downloadsError(commandErrorCode(error)) });
    } finally {
      if (alive.current) setBusy(false);
    }
  }

  return (
    <SettingsGroup>
      <SettingsRow label={text.cacheTitle}
        description={usage === null ? undefined : usage.removableCount === 0 ? text.cacheEmpty
          : text.ownUsageValue(size(usage.removableBytes), usage.removableCount)}>
        <HubButton size="sm" variant="secondary" icon={<Trash2 />} state={Boolean(busy) ? "busy" : "idle"}
          disabled={usage === null || usage.removableCount === 0} onClick={() => void clear()}>
          {text.cacheClear}
        </HubButton>
      </SettingsRow>
    </SettingsGroup>
  );
}
