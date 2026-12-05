import { Copy, RefreshCw, XCircle } from "lucide-react";
import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";

import {
  createSpaceShortCode,
  revokeSpaceShortCode,
  spaceShortCodes,
  type SpaceShortCode,
} from "../../bridge/shortCodesBridge";
import { commandErrorCode } from "../../bridge/scopedValidation";
import { useI18n } from "../../i18n/I18nProvider";
import { CodeLoader } from "../../shared/network/CodeLoader";
import { useCodeProgress } from "../../shared/network/useCodeProgress";
import { showsNetworkLoader, waitsForNetwork } from "../../shared/network/networkPhase";
import { currentNetworkPhase, useNetworkPhase } from "../../shared/network/useNetworkPhase";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { HubButton, type HubButtonState } from "../../shared/ui/primitive/HubButton";
import { HubCopyField } from "../../shared/ui/primitive/HubCopyField";
import { HubDisclosure } from "../../shared/ui/primitive/HubDisclosure";
import { HubQrFrame } from "../../shared/ui/primitive/HubQrFrame";
import { spaceShareLinkFor } from "../shortCodes/shortCode";
import { useCopyAction } from "../shortCodes/ShortCodeCard";

import { expiryTimerDelay, remainingTime } from "./inviteShare";
import { SpaceCodeForms, sharedCodeText } from "./SpaceCodeForms";
import { SCOPED_SPACE_LIST_KEY } from "./scopedSpaceQueryRuntime";
import { useScopedSpaceQuery } from "./scopedSpaceQueryStore";
import { inviteDialogJoinLinkAction } from "./scopedSpaceSettingsActions";
import { useLocalAccountId } from "./useInviteFlow";
import { clockTimeFormat } from "../../i18n/format";
import type { MessageCatalog } from "../../i18n/types";

/** The QR's size beside the code in the invite dialog. */
const INVITE_QR_SIZE = 104;

/** When a code stops, for comparing: a code without an expiry never does. */
function endsAt(code: SpaceShortCode): number {
  return code.expiresAtMs ?? Number.POSITIVE_INFINITY;
}

/**
 * When the code on screen stops working (pure), `null` for never: the short code's own end while
 * a short code is shown (picking a new lifetime makes a new short code, the code behind it keeps
 * its own end), else the code's.
 */
export function shownExpiry(code: SpaceShortCode): number | null {
  return code.shortCode === null ? code.expiresAtMs : code.shortCodeExpiresAtMs;
}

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
    if (code.inviteOperationId !== null || endsAt(code) <= nowMs) continue;
    if (best === null || endsAt(code) > endsAt(best)) best = code;
  }
  return best;
}

type CodeState =
  | { phase: "loading" }
  /** No code is shared yet: one is made once the network runs. */
  | { phase: "missing"; spaceId: string }
  | { phase: "ready"; code: SpaceShortCode }
  | { phase: "failed"; errorCode: string }
  | { phase: "revoked" }
  | { phase: "expired" };

/** The long join link behind "Full link": not made until it is asked for. */
export type LinkState =
  | { phase: "idle" }
  | { phase: "loading" }
  | { phase: "ready"; text: string }
  | { phase: "failed"; errorCode: string };

/** The name of the Space on screen, as the Space list holds it; "" until it is read. */
function useSpaceName(spaceId: string): string {
  const accountId = useLocalAccountId();
  const list = useScopedSpaceQuery(accountId, SCOPED_SPACE_LIST_KEY);
  return list?.kind === "spaceList"
    ? (list.spaces.find((space) => space.spaceId === spaceId)?.name ?? "")
    : "";
}

export interface InviteCodeViewProps {
  code: string;
  /** When it stops working, in words. */
  works: string;
  /** Who it lets in, in words: the join policy's. */
  uses: string;
  copyState: HubButtonState;
  /** What went wrong with the last copy, else null. */
  problem: string | null;
  linkOpen: boolean;
  link: LinkState;
  /** Every form the code is shared in, with its lifetime and Rotate code (`SpaceCodeForms`). */
  forms?: ReactNode;
  onCopy(): void;
  onRevoke(): void;
  onLinkOpenChange(open: boolean): void;
  onLinkRetry(): void;
}

/**
 * The code as the dialog shows it (test round 1 T41): large and readable in the look's mono face, its
 * QR beside it, when it stops working and what it does under the Space's join policy in plain
 * words (T69: an open Space lets the holder in, an approval Space lets them ask), Copy invite text and
 * Revoke code, and the long link collapsed behind "Full link".
 */
export function InviteCodeView({
  code,
  works,
  uses,
  copyState,
  problem,
  linkOpen,
  link,
  forms,
  onCopy,
  onRevoke,
  onLinkOpenChange,
  onLinkRetry,
}: InviteCodeViewProps) {
  const { messages } = useI18n();
  const text = messages.inviteFlow.share;
  return (
    <div data-scope="invite-code" data-part="root"
      className="hub-has-scope hub-scope-invite-code hub-has-part hub-part-root"
    >
      <div data-scope="invite-code" data-part="card"
        className="hub-has-scope hub-scope-invite-code hub-has-part hub-part-card"
      >
        <div data-scope="invite-code" data-part="main"
          className="hub-has-scope hub-scope-invite-code hub-has-part hub-part-main"
        >
          <p data-scope="invite-code" data-part="code" translate="no"
            className="hub-has-scope hub-scope-invite-code hub-has-part hub-part-code"
          >
            {code}
          </p>
          <p data-scope="invite-code" data-part="works" data-type="caption"
            className="hub-has-scope hub-scope-invite-code hub-has-part hub-part-works"
          >
            {works}
          </p>
          <p data-scope="invite-code" data-part="uses" data-type="caption"
            className="hub-has-scope hub-scope-invite-code hub-has-part hub-part-uses"
          >
            {uses}
          </p>
          <div data-scope="invite-code" data-part="actions"
            className="hub-has-scope hub-scope-invite-code hub-has-part hub-part-actions"
          >
            <HubButton
              type="button"
              variant="primary"
              size="sm"
              icon={<Copy aria-hidden="true" size={14} />}
              state={copyState}
              doneLabel={text.copied}
              onClick={onCopy}
            >
              {text.copyText}
            </HubButton>
            <HubButton
              type="button"
              variant="ghost"
              size="sm"
              icon={<XCircle aria-hidden="true" size={14} />}
              onClick={onRevoke}
            >
              {text.revoke}
            </HubButton>
          </div>
        </div>
        <HubQrFrame value={spaceShareLinkFor(code)} label={text.qr(code)} size={INVITE_QR_SIZE} />
      </div>
      {forms}
      <p data-scope="invite-code" data-part="message" role="status"
        className="hub-has-scope hub-scope-invite-code hub-has-part hub-part-message"
      >
        {problem}
      </p>
      <HubDisclosure
        open={linkOpen}
        onOpenChange={onLinkOpenChange}
        trigger={linkOpen ? text.hideLink : text.showLink}
      >
        <div data-scope="invite-code" data-part="link"
          className="hub-has-scope hub-scope-invite-code hub-has-part hub-part-link"
        >
          {link.phase === "ready" ? (
            <HubCopyField
              value={spaceShareLinkFor(link.text)}
              label={text.linkLabel}
              copyLabel={messages.scopedSpaces.copyLink}
              copiedLabel={text.copied}
              failedLabel={text.copyFailed}
            />
          ) : link.phase === "failed" ? (
            <>
              <p data-scope="invite-code" data-part="message" role="alert"
                className="hub-has-scope hub-scope-invite-code hub-has-part hub-part-message"
              >
                {messages.scopedSpaces.errorMessage(link.errorCode)}
              </p>
              <HubButton
                type="button"
                variant="secondary"
                size="sm"
                icon={<RefreshCw aria-hidden="true" size={14} />}
                onClick={onLinkRetry}
              >
                {text.retry}
              </HubButton>
            </>
          ) : (
            <p data-scope="invite-code" data-part="message" role="status"
              className="hub-has-scope hub-scope-invite-code hub-has-part hub-part-message"
            >
              {text.linkPreparing}
            </p>
          )}
        </div>
      </HubDisclosure>
    </div>
  );
}

/** When a code stops working, in words: its time left, or until it is revoked. */
export function codeWorks(
  text: MessageCatalog["inviteFlow"]["share"],
  expiresAtMs: number | null,
  localeTag: string,
): string {
  if (expiresAtMs === null) return text.worksUntilRevoked;
  const remaining = remainingTime(expiresAtMs, Date.now());
  const until = (
    remaining.unit === "days" || remaining.unit === "expired"
      ? new Intl.DateTimeFormat(localeTag, { month: "short", day: "numeric" })
      : clockTimeFormat(localeTag)
  ).format(expiresAtMs);
  return text.works(remaining, until);
}

/**
 * The Space's invite code to share yourself (plan slice FF1, test round 1 T41): the join link as a
 * one-line code to paste or scan (`YAPPERS:...`, `InviteCodeView`). Copy writes a short friendly
 * text -- the code, how to join with it, and the long link as the last line -- and "Show full link"
 * opens the long join link, made only when asked for and kept after. Revoke code (confirmed) stops
 * sharing the code, with New code after; a code that ran out while the dialog stayed open says so
 * and offers a new one. A code this device already shares is reused; one is made only when there
 * is none, once the network runs: until then, and while the code is made, the look's
 * `NetworkLoader` stands in (C27), and only a real failure shows its error with Try again. Answers
 * for an earlier Space never land.
 */
export function SpaceInviteCode({
  spaceId,
  policy,
}: {
  spaceId: string;
  /** The Space's join policy; an invite-only Space has no code to show. */
  policy: "open" | "approval";
}) {
  const { messages, localeTag } = useI18n();
  const text = messages.inviteFlow.share;
  const spaces = messages.scopedSpaces;
  const confirm = useConfirm();
  const spaceName = useSpaceName(spaceId);
  const [state, setState] = useState<CodeState>({ phase: "loading" });
  const [link, setLink] = useState<LinkState>({ phase: "idle" });
  const [linkOpen, setLinkOpen] = useState(false);
  const [note, setNote] = useState<string | null>(null);
  const copy = useCopyAction(text.copied);
  const network = useNetworkPhase();
  const [tries, setTries] = useState(0);
  const generationRef = useRef(0);
  const linkPromise = useRef<Promise<string | null> | null>(null);

  const create = useCallback(async () => {
    const generation = generationRef.current;
    setState({ phase: "loading" });
    try {
      const code = await createSpaceShortCode(spaceId);
      if (generationRef.current === generation) setState({ phase: "ready", code });
    } catch (error) {
      if (generationRef.current !== generation) return;
      const errorCode = commandErrorCode(error);
      // The network stopped running under the request: make the code again once it runs.
      setState(
        waitsForNetwork(errorCode) && currentNetworkPhase() === "connecting"
          ? { phase: "missing", spaceId }
          : { phase: "failed", errorCode },
      );
    }
  }, [spaceId]);

  useEffect(() => {
    const generation = generationRef.current + 1;
    generationRef.current = generation;
    setState({ phase: "loading" });
    setLink({ phase: "idle" });
    setLinkOpen(false);
    setNote(null);
    linkPromise.current = null;
    void spaceShortCodes(spaceId).then(
      (codes) => {
        if (generationRef.current !== generation) return;
        const shared = pickJoinCode(codes, Date.now());
        if (shared === null) setState({ phase: "missing", spaceId });
        else setState({ phase: "ready", code: shared });
      },
      (error: unknown) => {
        if (generationRef.current !== generation) return;
        setState({ phase: "failed", errorCode: commandErrorCode(error) });
      },
    );
  }, [spaceId]);

  // A Space without a shared code gets one once the network runs.
  useEffect(() => {
    if (state.phase === "missing" && state.spaceId === spaceId && network !== "connecting") {
      void create();
    }
  }, [create, network, spaceId, state]);

  // The code runs out while the dialog is open: say so and offer a new one.
  const shownCode = state.phase === "ready" ? state.code : null;
  useEffect(() => {
    // A shown short code ends on its own (`SpaceCodeForms` then shows the code behind it); only a
    // code with no short code on screen runs the dialog out.
    const expiresAtMs = shownCode === null || shownCode.shortCode !== null ? null : shownCode.expiresAtMs;
    if (shownCode === null || expiresAtMs === null) return undefined;
    const timer = setTimeout(
      () =>
        setState((current) =>
          current.phase === "ready" && current.code.code === shownCode.code
            ? { phase: "expired" }
            : current,
        ),
      expiryTimerDelay(expiresAtMs, Date.now()),
    );
    return () => clearTimeout(timer);
  }, [shownCode]);

  // A rotated (or ended) short code replaces the one on screen, for this Space's code only.
  const onCodeChanged = useCallback((next: SpaceShortCode) => {
    setState((current) =>
      current.phase === "ready" && current.code.code === next.code ? { phase: "ready", code: next } : current,
    );
  }, []);

  // The long join link, made the first time it is wanted (to show or to copy) and kept after.
  const ensureLink = useCallback((): Promise<string | null> => {
    if (linkPromise.current !== null) return linkPromise.current;
    const generation = generationRef.current;
    setLink({ phase: "loading" });
    const promise = inviteDialogJoinLinkAction(spaceId, Date.now()).then((result) => {
      if (generationRef.current !== generation) return null;
      if (result.ok) {
        setLink({ phase: "ready", text: result.linkText });
        return result.linkText;
      }
      // A failure is not remembered: asking again tries again.
      linkPromise.current = null;
      setLink({ phase: "failed", errorCode: result.errorCode });
      return null;
    });
    linkPromise.current = promise;
    return promise;
  }, [spaceId]);

  const waiting =
    state.phase === "loading" ||
    state.phase === "missing" ||
    (state.phase === "failed" && showsNetworkLoader(network, state));
  const step = useCodeProgress(waiting, network, `${spaceId}:${tries}`);
  if (waiting) {
    return (
      <div data-scope="invite-code" data-part="loading"
        className="hub-has-scope hub-scope-invite-code hub-has-part hub-part-loading"
      >
        <CodeLoader step={step} onRetry={() => { setTries((n) => n + 1); void create(); }} />
      </div>
    );
  }
  if (state.phase !== "ready") {
    const message =
      state.phase === "failed"
        ? spaces.errorMessage(state.errorCode)
        : state.phase === "revoked"
          ? text.revoked
          : text.expiredNotice;
    return (
      <div data-scope="invite-code" data-part="empty"
        className="hub-has-scope hub-scope-invite-code hub-has-part hub-part-empty"
      >
        <p
          data-scope="invite-code"
          data-part="message"
          role={state.phase === "failed" ? "alert" : "status"}
          className="hub-has-scope hub-scope-invite-code hub-has-part hub-part-message"
        >
          {message}
        </p>
        <HubButton
          type="button"
          variant="secondary"
          size="sm"
          icon={<RefreshCw aria-hidden="true" size={14} />}
          onClick={() => void create()}
        >
          {state.phase === "failed" ? text.retry : text.newCode}
        </HubButton>
      </div>
    );
  }

  const code = state.code;
  const shared = sharedCodeText(code);
  const generation = generationRef.current;
  return (
    <InviteCodeView
      code={shared}
      works={codeWorks(text, shownExpiry(code), localeTag)}
      uses={text.uses(policy)}
      copyState={copy.state}
      problem={copy.state === "failed" ? text.copyFailed : note}
      linkOpen={linkOpen}
      link={link}
      forms={
        <SpaceCodeForms
          code={code}
          approval={policy === "approval"}
          onChanged={onCodeChanged}
        />
      }
      onCopy={() =>
        copy.copy(async () => {
          setNote(null);
          const long = await ensureLink();
          if (generationRef.current !== generation) return null;
          if (long === null) setNote(text.copiedWithoutLink);
          return text.invitation(
            spaceName !== "" ? spaceName : text.thisSpace,
            shared,
            spaces.joinWithLink,
            long === null ? null : spaceShareLinkFor(long),
          );
        })
      }
      onRevoke={() =>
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
      onLinkOpenChange={(next) => {
        setLinkOpen(next);
        if (next && link.phase !== "ready") void ensureLink();
      }}
      onLinkRetry={() => void ensureLink()}
    />
  );
}
