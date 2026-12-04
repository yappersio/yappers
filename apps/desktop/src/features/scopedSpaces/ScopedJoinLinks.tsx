import { Copy, Link2 } from "lucide-react";
import { useCallback, useEffect, useRef, useState } from "react";

import type { ScopedJoinGuardResponse, ScopedJoinLinkSummary } from "../../bridge/scopedJoinBridge";
import type { SpaceCodeLifetime } from "../../bridge/shortCodesBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { HubSelect } from "../../shared/ui/overlay/HubSelect";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubSkeleton } from "../../shared/ui/primitive/HubSkeleton";
import { HubSwitch } from "../../shared/ui/primitive/HubSwitch";
import { useCopyAction } from "../shortCodes/ShortCodeCard";

import type { Remaining } from "./inviteShare";
import { JoinLinkCodeField, joinLinkShareText } from "./JoinLinkCodeField";
import { DEFAULT_SPACE_CODE_LIFETIME, SpaceCodeLifetimeSelect } from "./SpaceCodeForms";
import {
  createScopedJoinLinkAction,
  loadScopedJoinGuardAction,
  loadScopedJoinLinksAction,
  revokeScopedJoinLinkAction,
  scopedJoinLinkTextAction,
} from "./scopedSpaceSettingsActions";
import { clockTimeFormat } from "../../i18n/format";

const HOUR_MS = 60 * 60 * 1000;
/** A new link's lifetimes; `null` never expires. A week is the default. */
const LINK_EXPIRY_CHOICES: readonly (number | null)[] = [
  HOUR_MS / 2,
  HOUR_MS,
  6 * HOUR_MS,
  12 * HOUR_MS,
  24 * HOUR_MS,
  7 * 24 * HOUR_MS,
  null,
];
const DEFAULT_LINK_EXPIRY = 7 * 24 * HOUR_MS;
/** A new link's use limits (`ROOM_JOIN_LINK_MAX_USES` is 100); `null` has none. */
const LINK_USES_CHOICES: readonly (number | null)[] = [null, 1, 5, 10, 25, 50, 100];

function choiceValue(choice: number | null): string {
  return choice === null ? "none" : String(choice);
}

/** A link's time left, to the nearest day or hour: a new week-long link reads "7 days". */
function linkRemaining(expiresAtMs: number, nowMs: number): Remaining {
  const left = expiresAtMs - nowMs;
  if (left <= 0) return { unit: "expired" };
  const days = Math.round(left / (24 * HOUR_MS));
  if (days >= 1 && left >= 24 * HOUR_MS) return { unit: "days", count: days };
  if (left >= HOUR_MS) return { unit: "hours", count: Math.round(left / HOUR_MS) };
  return { unit: "minutes", count: Math.max(1, Math.ceil(left / 60_000)) };
}

/**
 * A Space's join links (6e E1): each one a signed record with its own
 * expiry, use limit and, under the Open policy, its own approval switch. The
 * form makes one and shows its text in a copy field; the list shows every
 * unrevoked link with its uses and time left, a copy button for the ones
 * this device holds the key of, and a confirmed revoke. A surge of joins
 * through this device's links (6e E3) shows above the list while it sends
 * them to approval. Read from the bridge into local state while settings
 * are open, guarded by a request generation so an answer for an earlier
 * Space never lands.
 */
export function ScopedJoinLinks({
  spaceId,
  policy,
}: {
  spaceId: string;
  policy: "approval" | "open";
}) {
  const { messages, localeTag } = useI18n();
  const text = messages.scopedSpaces;
  const admin = messages.spaceAdmin;
  const confirm = useConfirm();
  const [links, setLinks] = useState<ScopedJoinLinkSummary[] | null>(null);
  const [guard, setGuard] = useState<ScopedJoinGuardResponse | null>(null);
  const [loadErrorCode, setLoadErrorCode] = useState<string | null>(null);
  const [expiry, setExpiry] = useState<number | null>(DEFAULT_LINK_EXPIRY);
  const [maxUses, setMaxUses] = useState<number | null>(null);
  const [requiresApproval, setRequiresApproval] = useState(false);
  const [shortLifetime, setShortLifetime] = useState<SpaceCodeLifetime>(DEFAULT_SPACE_CODE_LIFETIME);
  const [creating, setCreating] = useState(false);
  const [createErrorCode, setCreateErrorCode] = useState<string | null>(null);
  const [created, setCreated] = useState<{
    linkText: string;
    linkOperationId: string;
    shortLifetime: SpaceCodeLifetime;
    approval: boolean;
  } | null>(null);
  const [nowMs, setNowMs] = useState(() => Date.now());
  const generationRef = useRef(0);

  const load = useCallback(() => {
    const generation = generationRef.current;
    void loadScopedJoinLinksAction(spaceId).then((result) => {
      if (generationRef.current !== generation) return;
      setNowMs(Date.now());
      if (result.ok) {
        setLinks(result.links);
        setLoadErrorCode(null);
      } else {
        setLoadErrorCode(result.errorCode);
      }
    });
    void loadScopedJoinGuardAction(spaceId).then((result) => {
      if (generationRef.current !== generation) return;
      setGuard(result.ok ? result.guard : null);
    });
  }, [spaceId]);

  useEffect(() => {
    generationRef.current += 1;
    setLinks(null);
    setGuard(null);
    setLoadErrorCode(null);
    setCreated(null);
    setCreateErrorCode(null);
    load();
  }, [load]);

  async function create() {
    if (creating) return;
    if (links !== null && links.filter((link) => link.admits &&
      (link.expiresAtMs === null || link.expiresAtMs > Date.now())).length >= 64) {
      setCreateErrorCode("scoped_join_links_full");
      return;
    }
    const generation = generationRef.current;
    setCreating(true);
    setCreateErrorCode(null);
    const approval = policy === "approval" || requiresApproval;
    const lifetime = shortLifetime;
    const result = await createScopedJoinLinkAction(spaceId, {
      expiresInMs: expiry,
      maxUses,
      requiresApproval: policy === "open" && requiresApproval,
    });
    if (generationRef.current !== generation) return;
    setCreating(false);
    if (!result.ok) {
      setCreateErrorCode(result.errorCode);
      return;
    }
    setCreated({
      linkText: result.linkText,
      linkOperationId: result.linkOperationId,
      shortLifetime: lifetime,
      approval,
    });
    load();
  }

  function revoke(link: ScopedJoinLinkSummary) {
    void confirm({
      title: text.joinLinkRevokeTitle,
      description: text.joinLinkRevokeDetail,
      confirmLabel: text.joinLinkRevokeConfirm,
      tone: "danger",
      action: async () => {
        const result = await revokeScopedJoinLinkAction(spaceId, link.linkOperationId);
        // A link that is already gone is what was asked for.
        if (!result.ok && result.errorCode !== "scoped_not_found") {
          return { ok: false, message: text.errorMessage(result.errorCode) };
        }
        setCreated(null);
        load();
        return { ok: true };
      },
    });
  }

  return (
    <div data-scope="space-join-policy" data-part="link"
      className="hub-has-scope hub-scope-space-join-policy hub-has-part hub-part-link"
    >
      {guard !== null && guard.surgeUntilMs !== null && (
        <p data-scope="space-join-policy" data-part="surge" role="status"
          className="hub-has-scope hub-scope-space-join-policy hub-has-part hub-part-surge"
        >
          {text.joinSurge(
            guard.recentJoins,
            clockTimeFormat(localeTag).format(
              guard.surgeUntilMs,
            ),
          )}
        </p>
      )}
      <div data-scope="space-join-policy" data-part="link-options"
        className="hub-has-scope hub-scope-space-join-policy hub-has-part hub-part-link-options"
      >
        <HubSelect
          label={text.joinLinkExpiryLabel}
          value={choiceValue(expiry)}
          options={LINK_EXPIRY_CHOICES.map((choice) => ({
            value: choiceValue(choice),
            label: text.joinLinkExpiry(choice),
          }))}
          placeholder={text.joinLinkExpiryLabel}
          size="sm"
          disabled={creating}
          onValueChange={(next) => {
            const parsed = LINK_EXPIRY_CHOICES.find((choice) => choiceValue(choice) === next);
            if (parsed !== undefined) setExpiry(parsed);
          }}
        />
        <HubSelect
          label={text.joinLinkUsesLabel}
          value={choiceValue(maxUses)}
          options={LINK_USES_CHOICES.map((choice) => ({
            value: choiceValue(choice),
            label: text.joinLinkUses(choice),
          }))}
          placeholder={text.joinLinkUsesLabel}
          size="sm"
          disabled={creating}
          onValueChange={(next) => {
            const parsed = LINK_USES_CHOICES.find((choice) => choiceValue(choice) === next);
            if (parsed !== undefined) setMaxUses(parsed);
          }}
        />
      </div>
      <SpaceCodeLifetimeSelect
        value={shortLifetime}
        approval={policy === "approval" || requiresApproval}
        disabled={creating}
        onChange={setShortLifetime}
      />
      {policy === "open" && (
        <HubSwitch
          checked={requiresApproval}
          onCheckedChange={setRequiresApproval}
          label={text.joinLinkApprovalLabel}
          size="sm"
          disabled={creating}
        />
      )}
      <HubButton type="button" variant="secondary" size="sm" state={Boolean(creating) ? "busy" : "idle"} onClick={() => void create()}>
        <Link2 aria-hidden="true" size={14} />
        {creating ? text.joinLinkCreating : text.joinLinkCreate}
      </HubButton>
      {created !== null && (
        <JoinLinkCodeField
          key={created.linkOperationId}
          spaceId={spaceId}
          linkOperationId={created.linkOperationId}
          linkText={created.linkText}
          shortLifetime={created.shortLifetime}
          approval={created.approval}
          label={admin.joinLinkLabel}
          copyLabel={text.copyLink}
          copiedLabel={text.copied}
          failedLabel={text.copyFailed}
        />
      )}
      <p data-scope="space-join-policy" data-part="message" role={createErrorCode !== null ? "alert" : undefined}
        className="hub-has-scope hub-scope-space-join-policy hub-has-part hub-part-message"
      >
        {createErrorCode !== null ? text.errorMessage(createErrorCode) : null}
      </p>
      {loadErrorCode !== null ? (
        <p data-scope="space-join-policy" data-part="error" role="alert"
          className="hub-has-scope hub-scope-space-join-policy hub-has-part hub-part-error"
        >
          {text.errorMessage(loadErrorCode)}
        </p>
      ) : links === null ? (
        <div data-scope="space-join-policy" data-part="loading" role="status" aria-label={text.joinLinksLoading}
          className="hub-has-scope hub-scope-space-join-policy hub-has-part hub-part-loading"
        >
          <HubSkeleton shape="rect" />
        </div>
      ) : (
        links.length > 0 && (
          <section data-scope="space-join-policy" data-part="links" aria-label={text.joinLinksHeading}
            className="hub-has-scope hub-scope-space-join-policy hub-has-part hub-part-links"
          >
            <h4 data-scope="space-join-policy" data-part="links-heading" data-type="caption"
              className="hub-has-scope hub-scope-space-join-policy hub-has-part hub-part-links-heading"
            >
              {text.joinLinksHeading}
            </h4>
            <ul data-scope="space-join-policy" data-part="link-list"
              className="hub-has-scope hub-scope-space-join-policy hub-has-part hub-part-link-list"
            >
              {links.map((link, index) => (
                <JoinLinkRow
                  key={link.linkOperationId}
                  spaceId={spaceId}
                  link={link}
                  index={index + 1}
                  nowMs={nowMs}
                  onRevoke={revoke}
                />
              ))}
            </ul>
          </section>
        )
      )}
    </div>
  );
}

function JoinLinkRow({
  spaceId,
  link,
  index,
  nowMs,
  onRevoke,
}: {
  spaceId: string;
  link: ScopedJoinLinkSummary;
  index: number;
  nowMs: number;
  onRevoke(link: ScopedJoinLinkSummary): void;
}) {
  const { messages } = useI18n();
  const text = messages.scopedSpaces;
  const copy = useCopyAction(text.copied);
  const details = [
    text.joinLinkUsed(link.uses, link.maxUses),
    text.joinLinkLeft(link.expiresAtMs === null ? null : linkRemaining(link.expiresAtMs, nowMs)),
    ...(link.requiresApproval ? [text.joinLinkNeedsApproval] : []),
    ...(link.admits ? [] : [text.joinLinkStopped]),
    ...(link.own ? [] : [text.joinLinkOtherDevice]),
  ];
  return (
    <li data-scope="space-join-policy" data-part="link-item" data-admits={link.admits ? "" : undefined}
      className="hub-has-scope hub-scope-space-join-policy hub-has-part hub-part-link-item"
    >
      <span data-scope="space-join-policy" data-part="link-detail" data-type="caption"
        className="hub-has-scope hub-scope-space-join-policy hub-has-part hub-part-link-detail"
      >
        {details.join(" \u00b7 ")}
      </span>
      <div data-scope="space-join-policy" data-part="link-actions"
        className="hub-has-scope hub-scope-space-join-policy hub-has-part hub-part-link-actions"
      >
        {link.own && link.admits && (
          <HubButton
            type="button"
            variant="secondary"
            size="xs"
            icon={<Copy aria-hidden="true" size={12} />}
            state={copy.state}
            doneLabel={text.copied}
            aria-label={text.joinLinkCopyLabel(index)}
            onClick={() =>
              copy.copy(() =>
                joinLinkShareText(spaceId, link.linkOperationId, async () => {
                  const result = await scopedJoinLinkTextAction(spaceId, link.linkOperationId);
                  return result.ok ? result.linkText : null;
                }),
              )
            }
          >
            {text.copyLink}
          </HubButton>
        )}
        <HubButton
          type="button"
          variant="ghost"
          size="xs"
          aria-label={text.joinLinkRevokeLabel(index)}
          onClick={() => onRevoke(link)}
        >
          {text.joinLinkRevoke}
        </HubButton>
      </div>
    </li>
  );
}
