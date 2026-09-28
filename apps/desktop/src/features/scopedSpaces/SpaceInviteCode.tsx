import { Link2, RefreshCw, XCircle } from "lucide-react";
import { useCallback, useEffect, useRef, useState } from "react";

import {
  createSpaceShortCode,
  revokeSpaceShortCode,
  spaceShortCodes,
  type SpaceShortCode,
} from "../../bridge/shortCodesBridge";
import { commandErrorCode } from "../../bridge/scopedValidation";
import { useI18n } from "../../i18n/I18nProvider";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubSkeleton } from "../../shared/ui/primitive/HubSkeleton";
import { ShortCodeCard, useCopyAction } from "../shortCodes/ShortCodeCard";

import { createScopedJoinLinkAction } from "./scopedSpaceSettingsActions";

/** The QR's size beside the code in the invite dialog. */
const INVITE_QR_SIZE = 112;

/**
 * The join-link code this device already shares for a Space (pure): a live
 * code for the join link (no invite behind it), the one that lasts longest.
 */
export function pickJoinCode(
  codes: readonly SpaceShortCode[],
  nowMs: number,
): SpaceShortCode | null {
  let best: SpaceShortCode | null = null;
  for (const code of codes) {
    if (code.inviteOperationId !== null || code.expiresAtMs <= nowMs) continue;
    if (best === null || code.expiresAtMs > best.expiresAtMs) best = code;
  }
  return best;
}

type CodeState =
  | { phase: "loading" }
  | { phase: "ready"; code: SpaceShortCode }
  | { phase: "failed"; errorCode: string }
  | { phase: "revoked" };

/**
 * The invite dialog's short code (plan slice FF1): the Space's join link as
 * a code people can read out or type (`XXXX-XXXX`), with Copy code, its QR
 * and when it stops working; Copy long link makes and copies the long join
 * link as the fallback, and Revoke code (confirmed) stops sharing it, with
 * New code after. A code this device already shares is reused; one is made
 * only when there is none. Answers for an earlier Space never land.
 */
export function SpaceInviteCode({ spaceId }: { spaceId: string }) {
  const { messages, localeTag } = useI18n();
  const text = messages.shortCodes;
  const spaces = messages.scopedSpaces;
  const confirm = useConfirm();
  const [state, setState] = useState<CodeState>({ phase: "loading" });
  const [linkErrorCode, setLinkErrorCode] = useState<string | null>(null);
  const copyLink = useCopyAction(text.longLinkCopied);
  const generationRef = useRef(0);

  const create = useCallback(async () => {
    const generation = generationRef.current;
    setState({ phase: "loading" });
    try {
      const code = await createSpaceShortCode(spaceId);
      if (generationRef.current === generation) setState({ phase: "ready", code });
    } catch (error) {
      if (generationRef.current === generation) {
        setState({ phase: "failed", errorCode: commandErrorCode(error) });
      }
    }
  }, [spaceId]);

  useEffect(() => {
    const generation = generationRef.current + 1;
    generationRef.current = generation;
    setState({ phase: "loading" });
    setLinkErrorCode(null);
    void spaceShortCodes(spaceId).then(
      (codes) => {
        if (generationRef.current !== generation) return;
        const shared = pickJoinCode(codes, Date.now());
        if (shared === null) void create();
        else setState({ phase: "ready", code: shared });
      },
      (error: unknown) => {
        if (generationRef.current !== generation) return;
        setState({ phase: "failed", errorCode: commandErrorCode(error) });
      },
    );
  }, [create, spaceId]);

  if (state.phase === "loading") {
    return (
      <div data-scope="short-code" data-part="loading" role="status" aria-label={text.spaceCodePreparing}>
        <HubSkeleton shape="rect" />
      </div>
    );
  }
  if (state.phase === "failed" || state.phase === "revoked") {
    const failed = state.phase === "failed";
    return (
      <div data-scope="short-code" data-part="empty">
        <p data-scope="short-code" data-part="message" role={failed ? "alert" : "status"}>
          {failed ? spaces.errorMessage(state.errorCode) : text.revoked}
        </p>
        <HubButton
          type="button"
          variant="secondary"
          size="sm"
          icon={<RefreshCw aria-hidden="true" size={14} />}
          onClick={() => void create()}
        >
          {failed ? text.spaceCodeRetry : text.newCode}
        </HubButton>
      </div>
    );
  }

  const code = state.code;
  const expires = new Intl.DateTimeFormat(localeTag, {
    dateStyle: "medium",
    timeStyle: "short",
  }).format(code.expiresAtMs);
  const generation = generationRef.current;
  return (
    <>
      <ShortCodeCard
        kind="space"
        code={code.code}
        caption={text.spaceCodeExpires(expires)}
        qrSize={INVITE_QR_SIZE}
        actions={
          <>
            <HubButton
              type="button"
              variant="secondary"
              size="sm"
              icon={<Link2 aria-hidden="true" size={14} />}
              state={copyLink.state}
              doneLabel={text.longLinkCopied}
              onClick={() =>
                copyLink.copy(async () => {
                  setLinkErrorCode(null);
                  const result = await createScopedJoinLinkAction(spaceId);
                  if (result.ok) return result.linkText;
                  if (generationRef.current === generation) setLinkErrorCode(result.errorCode);
                  return null;
                })
              }
            >
              {text.copyLongLink}
            </HubButton>
            <HubButton
              type="button"
              variant="quiet"
              size="sm"
              icon={<XCircle aria-hidden="true" size={14} />}
              onClick={() =>
                void confirm({
                  title: text.revokeTitle,
                  description: text.revokeDetail,
                  confirmLabel: text.revokeConfirm,
                  tone: "danger",
                  action: async () => {
                    try {
                      await revokeSpaceShortCode(code.code);
                    } catch (error) {
                      return { ok: false, message: spaces.errorMessage(commandErrorCode(error)) };
                    }
                    if (generationRef.current === generation) setState({ phase: "revoked" });
                    return { ok: true };
                  },
                })
              }
            >
              {text.revokeCode}
            </HubButton>
          </>
        }
      />
      <p data-scope="short-code" data-part="message" role={linkErrorCode !== null ? "alert" : undefined}>
        {linkErrorCode !== null
          ? spaces.errorMessage(linkErrorCode)
          : copyLink.state === "failed"
            ? text.copyFailed
            : null}
      </p>
    </>
  );
}
