// The Space's banned people (0.0.1 test #93), a page of Space settings > Moderation for members
// who may ban or unban -- never part of the member list, which a hundred bans would bury. Read
// through the bridge when the page opens and again whenever the Space changes. Built for hundreds:
// the rows are virtualized and a field filters them by name. Each row names the person as the
// reader knows them (a friend's card; else "Name unavailable", the account code only in its
// tooltip), says when they were banned and by whom, and offers Unban behind a confirmation.

import { useVirtualizer } from "@tanstack/react-virtual";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import { scopedSpaceBans, type ScopedSpaceBan } from "../../bridge/scopedModerationBridge";
import { commandErrorCode } from "../../bridge/scopedValidation";
import { useI18n } from "../../i18n/I18nProvider";
import { accountFingerprint } from "../../shared/format/accountFingerprint";
import { toast } from "../../shared/ui/overlay/toast";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { HubAvatar } from "../../shared/ui/primitive/HubAvatar";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubEmptyState } from "../../shared/ui/primitive/HubEmptyState";
import { HubSearchField } from "../../shared/ui/primitive/HubSearchField";
import { HubSkeleton } from "../../shared/ui/primitive/HubSkeleton";
import { HubTooltip } from "../../shared/ui/primitive/HubTooltip";

import { unbanScopedMemberAction } from "./scopedModerationActions";
import { scopedSpaceQueryStore } from "./scopedSpaceQueryStore";
import { useSpaceInvalidation } from "./useSpaceInvalidation";

const ROW_HEIGHT = 64;

/** A banned person as the page names them. */
export interface BanNaming {
  /** The name this device holds of the account, or `null`. */
  nameOf(accountId: string): string | null;
}

/** The bans whose person's name holds `query` (case and diacritics ignored); all of them for an empty query. */
export function filterBans(
  bans: readonly ScopedSpaceBan[],
  query: string,
  nameOf: (accountId: string) => string | null,
  locale: string,
): ScopedSpaceBan[] {
  const fold = (text: string) =>
    text.normalize("NFKD").replace(/\p{M}/gu, "").toLocaleLowerCase(locale);
  const wanted = fold(query.trim());
  if (wanted.length === 0) return [...bans];
  return bans.filter((ban) => fold(nameOf(ban.accountId) ?? "").includes(wanted));
}

type Read =
  | { phase: "loading" }
  | { phase: "ready"; bans: ScopedSpaceBan[] }
  | { phase: "error"; errorCode: string };

export function ScopedBannedPage({ spaceId, naming }: { spaceId: string; naming: BanNaming }) {
  const { localeTag, messages } = useI18n();
  const text = messages.scopedSpaces;
  const confirm = useConfirm();
  const [read, setRead] = useState<Read>({ phase: "loading" });
  const [query, setQuery] = useState("");

  const load = useCallback(() => {
    scopedSpaceBans(spaceId).then(
      (bans) => setRead({ phase: "ready", bans }),
      (error: unknown) =>
        setRead((current) =>
          current.phase === "ready" ? current : { phase: "error", errorCode: commandErrorCode(error) },
        ),
    );
  }, [spaceId]);
  useEffect(load, [load]);
  useSpaceInvalidation(spaceId, load);

  const { nameOf } = naming;
  const shown = useMemo(
    () => (read.phase === "ready" ? filterBans(read.bans, query, nameOf, localeTag) : []),
    [localeTag, nameOf, query, read],
  );
  const scroller = useRef<HTMLDivElement | null>(null);
  const virtualizer = useVirtualizer<HTMLDivElement, HTMLLIElement>({
    count: shown.length,
    getScrollElement: () => scroller.current,
    overscan: 6,
    estimateSize: () => ROW_HEIGHT,
    getItemKey: (index) => shown[index]?.accountId ?? index,
    initialRect: { width: 420, height: 400 },
  });
  const date = useMemo(() => new Intl.DateTimeFormat(localeTag, { dateStyle: "medium" }), [localeTag]);

  function unban(ban: ScopedSpaceBan) {
    const name = nameOf(ban.accountId) ?? text.bansUnknownPerson;
    void confirm({
      title: text.unbanTitle(name),
      description: text.unbanDetail,
      confirmLabel: text.unbanMember,
      action: async () => {
        const result = await unbanScopedMemberAction(scopedSpaceQueryStore, spaceId, ban.accountId);
        if (!result.ok) return { ok: false, message: text.errorMessage(result.errorCode) };
        toast.show({ tone: "positive", title: text.unbanned(name) });
        load();
        return { ok: true };
      },
    });
  }

  return (
    <div data-scope="space-bans" data-part="root"
      className="hub-empty-body hub-has-scope hub-scope-space-bans hub-has-part hub-part-root"
    >
      <div data-scope="space-bans" data-part="head"
        className="hub-has-scope hub-scope-space-bans hub-has-part hub-part-head"
      >
        <h5 data-scope="word-filter" data-part="group-title" data-type="panel-title"
          className="hub-has-scope hub-scope-word-filter hub-has-part hub-part-group-title"
        >
          {text.bannedHeading}
          {read.phase === "ready" && read.bans.length > 0 && (
            <span data-scope="space-bans" data-part="count" data-numeric=""
              className="hub-has-scope hub-scope-space-bans hub-has-part hub-part-count"
            >
              {read.bans.length}
            </span>
          )}
        </h5>
      </div>

      {read.phase === "loading" && (
        <div data-scope="space-bans" data-part="loading" role="status" aria-label={text.bansLoading}
          className="hub-has-scope hub-scope-space-bans hub-has-part hub-part-loading"
        >
          <HubSkeleton shape="line" width="long" />
          <HubSkeleton shape="line" width="medium" />
        </div>
      )}
      {read.phase === "error" && (
        <HubEmptyState
          kind="error"
          description={text.errorMessage(read.errorCode)}
          actions={
            <HubButton type="button" variant="secondary" size="sm" onClick={load}>
              {text.retry}
            </HubButton>
          }
        />
      )}
      {read.phase === "ready" && read.bans.length === 0 && <HubEmptyState description={text.bansEmpty} />}
      {read.phase === "ready" && read.bans.length > 0 && (
        <>
          <HubSearchField
            label={text.bansSearchLabel}
            placeholder={text.bansSearchPlaceholder}
            value={query}
            onValueChange={setQuery}
            clearLabel={messages.spaceAdmin.findClear}
          />
          {shown.length === 0 ? (
            <HubEmptyState description={text.bansNoMatch} />
          ) : (
            <div ref={scroller} data-scope="space-bans" data-part="scroller"
              className="hub-has-scope hub-scope-space-bans hub-has-part hub-part-scroller"
            >
              <ul data-scope="space-bans" data-part="list" style={{ blockSize: virtualizer.getTotalSize() }}
                className="hub-has-scope hub-scope-space-bans hub-has-part hub-part-list"
              >
                {virtualizer.getVirtualItems().map((item) => {
                  const ban = shown[item.index];
                  if (ban === undefined) return null;
                  const name = nameOf(ban.accountId);
                  const by = ban.bannedByAccountId === null ? null : nameOf(ban.bannedByAccountId);
                  const label = name ?? text.bansUnknownPerson;
                  return (
                    <li
                      key={item.key}
                      ref={virtualizer.measureElement}
                      data-index={item.index}
                      data-scope="space-bans"
                      data-part="row"
                      style={{ transform: `translateY(${item.start}px)` }}
                      className="hub-has-scope hub-scope-space-bans hub-has-part hub-part-row"
                    >
                      <HubAvatar seed={ban.accountId} name={name ?? ""} size="md" standalone={false} />
                      <span data-scope="space-bans" data-part="text"
                        className="hub-has-scope hub-scope-space-bans hub-has-part hub-part-text"
                      >
                        <HubTooltip kind="description" content={accountFingerprint(ban.accountId)}>
                          <span data-scope="space-bans" data-part="name" data-type="row-title" data-user-text="" data-truncate=""
                            className="hub-has-scope hub-scope-space-bans hub-has-part hub-part-name"
                          >
                            {label}
                          </span>
                        </HubTooltip>
                        <span data-scope="space-bans" data-part="meta" data-type="caption"
                          className="hub-has-scope hub-scope-space-bans hub-has-part hub-part-meta"
                        >
                          {text.bansMeta(
                            ban.bannedAtMs === null ? null : date.format(ban.bannedAtMs),
                            ban.bannedByAccountId === null ? null : (by ?? text.bansUnknownPerson),
                          )}
                        </span>
                      </span>
                      <HubButton
                        type="button"
                        variant="secondary"
                        size="sm"
                        aria-label={text.unbanMemberLabel(label)}
                        onClick={() => unban(ban)}
                      >
                        {text.unbanMember}
                      </HubButton>
                    </li>
                  );
                })}
              </ul>
            </div>
          )}
        </>
      )}
    </div>
  );
}
