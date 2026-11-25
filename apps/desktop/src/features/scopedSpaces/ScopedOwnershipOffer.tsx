import {
  useCallback,
  useEffect,
  useId,
  useReducer,
  useRef,
  useState,
  type ReactNode,
} from "react";

import { useI18n } from "../../i18n/I18nProvider";
import type { MessageCatalog } from "../../i18n/types";
import { HubDialog } from "../../shared/ui/overlay/HubDialog";
import { toast } from "../../shared/ui/overlay/toast";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubField } from "../../shared/ui/primitive/HubField";
import { HubTextField } from "../../shared/ui/primitive/HubTextField";
import { announceMessage } from "../../shared/ui/primitive/liveAnnouncer";
import { AccountIdentity } from "../../shared/ui/identity/AccountIdentity";
import { useCanonicalStore } from "../../state/canonical/canonicalStore";

import { useRootPassword } from "../lock/useRootPassword";
import { offerScopedOwnershipAction } from "./scopedRoleActions";
import { scopedRosterStanding } from "./scopedModerationActions";
import { SCOPED_SPACE_LIST_KEY } from "./scopedSpaceQueryRuntime";
import { scopedSpaceQueryStore } from "./scopedSpaceQueryStore";

type SpacesText = MessageCatalog["scopedSpaces"];

/** The words an offer refusal shows in the dialog's feedback line. */
export function scopedOfferErrorMessage(code: string, name: string, text: SpacesText): string {
  switch (code) {
    case "scoped_ownership_offer_not_owner":
      return text.offerRejected;
    case "scoped_ownership_offer_self":
      return text.offerSelf;
    case "scoped_ownership_offer_closed":
      return text.offerStale;
    case "scoped_not_member":
      return text.memberNoLongerMember(name);
    default:
      return text.errorMessage(code);
  }
}

/** A name as the typed check compares it: NFC, trimmed, whitespace runs as one space. */
export function squashTypedName(value: string): string {
  return value.normalize("NFC").trim().replace(/\s+/gu, " ");
}

/**
 * What the offer's last step asks the owner to type: the Space's name,
 * or the heir's name when the Space's name is blank.
 */
export function scopedOfferExpected(
  spaceName: string,
  heirName: string,
): { expected: string; kind: "space" | "owner" } {
  const space = squashTypedName(spaceName);
  return space.length > 0
    ? { expected: space, kind: "space" }
    : { expected: squashTypedName(heirName), kind: "owner" };
}

/**
 * Whether `typed` is the expected name: exact and case-sensitive once both
 * are NFC and squashed (no case folding, so a Turkish dotted and dotless i
 * stay apart); spaces around it and doubled inside it do not count.
 */
export function scopedOfferNameMatches(typed: string, expected: string): boolean {
  const want = squashTypedName(expected);
  return want.length > 0 && squashTypedName(typed) === want;
}

export interface OfferDialogState {
  step: "explain" | "confirm";
  typed: string;
  busy: boolean;
  failure: string | null;
}

export type OfferDialogAction =
  | { kind: "continue" }
  | { kind: "type"; value: string }
  | { kind: "submit" }
  | { kind: "failed"; message: string }
  | { kind: "done" };

export const OFFER_DIALOG_START: OfferDialogState = {
  step: "explain",
  typed: "",
  busy: false,
  failure: null,
};

/**
 * The dialog's steps (pure): Continue moves on, typing clears a refusal, an
 * offer runs once, and a finished one leaves busy (the busy spinner's endless
 * animation would otherwise hold the dialog's exit).
 */
export function offerDialogReducer(
  state: OfferDialogState,
  action: OfferDialogAction,
): OfferDialogState {
  switch (action.kind) {
    case "continue":
      return state.step === "explain" ? { ...state, step: "confirm" } : state;
    case "type":
      return state.busy ? state : { ...state, typed: action.value, failure: null };
    case "submit":
      return state.step === "confirm" && !state.busy
        ? { ...state, busy: true, failure: null }
        : state;
    case "failed":
      return { ...state, busy: false, failure: action.message };
    case "done":
      return { ...state, busy: false };
  }
}

/** Whether the last step's Offer ownership may run now. */
export function offerDialogReady(state: OfferDialogState, expected: string): boolean {
  return state.step === "confirm" && !state.busy && scopedOfferNameMatches(state.typed, expected);
}

/**
 * Whether the query store still has the reader owning `spaceId` and
 * `accountId` as another member of it: what an offer needs. A member the
 * loaded pages do not hold yet (picked from a search) is not taken for gone
 * (`scopedRosterStanding`); the backend checks its membership.
 */
export function scopedOfferStillPossible(spaceId: string, accountId: string): boolean {
  const list = scopedSpaceQueryStore.getState().entries[SCOPED_SPACE_LIST_KEY];
  const owning =
    list?.kind === "spaceList" &&
    list.spaces.some((space) => space.spaceId === spaceId && space.isOwner);
  const member = scopedRosterStanding(scopedSpaceQueryStore, spaceId, accountId);
  if (member === "departed") return false;
  return owning && (member === "unknown" || (!member.isOwner && !member.isLocal));
}

/** One offer the owner started: to whom, and where focus lands after it. */
export interface OfferTarget {
  spaceId: string;
  spaceName: string;
  accountId: string;
  name: string;
  /**
   * Where focus goes after an offer, and on Cancel or Escape when the
   * opener is gone (a menu item): the member's row, or the settings' Owner line.
   */
  focusTarget(): HTMLElement | null;
}

/**
 * The ownership offer (design-system 7.4, 7.5; ADR 0063), one alert dialog
 * in two steps. The first names the Space and the heir and says what follows
 * (nothing moves until they accept; then the owner's rights go and the new
 * owner can remove the reader's Admin status), with Continue. Continue swaps
 * the body in place and puts focus in the name field: Offer ownership waits
 * for the Space's name (the heir's, when the Space has none) typed exactly,
 * shown as a chip in the prompt, and runs while the dialog stays open and
 * busy; the account root's password, when one is set, is asked for before it
 * signs. A refusal shows in its feedback line. Cancel and Escape return focus
 * to the opener (else `focusTarget`); success says it was offered in the live
 * region and moves focus to `focusTarget`. The dialog closes with a note when
 * the offer stops making sense meanwhile (the reader no longer owns the
 * Space, or the member left).
 */
export function ScopedOfferDialog({
  target,
  onClose,
}: {
  target: OfferTarget | null;
  onClose(): void;
}) {
  const { messages } = useI18n();
  // The last target stays on screen while the exit plays.
  const last = useRef<OfferTarget | null>(null);
  if (target !== null) last.current = target;
  const shown = target ?? last.current;
  if (shown === null) return null;
  return (
    <OfferDialogBody
      key={`${shown.spaceId}:${shown.accountId}`}
      target={shown}
      open={target !== null}
      onClose={onClose}
      text={messages.scopedSpaces}
      closeLabel={messages.common.close}
      cancelLabel={messages.common.cancel}
    />
  );
}

function OfferDialogBody({
  target,
  open,
  onClose,
  text,
  closeLabel,
  cancelLabel,
}: {
  target: OfferTarget;
  open: boolean;
  onClose(): void;
  text: SpacesText;
  closeLabel: string;
  cancelLabel: string;
}) {
  const [state, dispatch] = useReducer(offerDialogReducer, OFFER_DIALOG_START);
  const localAccountId = useCanonicalStore((snapshot) =>
    snapshot.loadState.kind === "ready" &&
    snapshot.loadState.snapshot.account.state === "ready"
      ? snapshot.loadState.snapshot.account.accountId
      : "",
  );
  const password = useRootPassword(localAccountId);
  const cancelRef = useRef<HTMLButtonElement>(null);
  const fieldRef = useRef<HTMLInputElement>(null);
  const succeeded = useRef(false);
  const busyRef = useRef(false);
  const fieldId = useId();
  const { spaceId, spaceName, accountId, name } = target;
  const { expected, kind } = scopedOfferExpected(spaceName, name);
  const ready = offerDialogReady(state, expected);

  // Continue swaps the body: the field takes focus in the same dialog.
  useEffect(() => {
    if (state.step === "confirm") fieldRef.current?.focus({ preventScroll: true });
  }, [state.step]);

  // An offer that stops making sense closes the dialog and says why (never mid-offer).
  useEffect(() => {
    if (!open) return undefined;
    const check = () => {
      if (busyRef.current || succeeded.current || scopedOfferStillPossible(spaceId, accountId)) return;
      onClose();
      toast.show({ tone: "info", title: text.offerStale });
    };
    check();
    return scopedSpaceQueryStore.subscribe(check);
  }, [accountId, onClose, open, spaceId, text]);

  async function offer() {
    if (!ready) return;
    const secret = await password.request();
    if (secret === null) return;
    dispatch({ kind: "submit" });
    busyRef.current = true;
    const result = await offerScopedOwnershipAction(scopedSpaceQueryStore, spaceId, accountId, secret);
    if (!result.ok) {
      busyRef.current = false;
      dispatch({ kind: "failed", message: scopedOfferErrorMessage(result.errorCode, name, text) });
      return;
    }
    succeeded.current = true;
    busyRef.current = false;
    dispatch({ kind: "done" });
    announceMessage(text.offerDone(name, spaceName));
    onClose();
    window.requestAnimationFrame(() => target.focusTarget()?.focus());
  }

  const confirming = state.step === "confirm";
  return (
    <>
      <HubDialog
        open={open}
        onClose={() => {
          if (!state.busy) onClose();
        }}
        role="alertdialog"
        size="sm"
        title={confirming ? text.offerConfirmTitle(spaceName) : text.offerOwnershipTitle(spaceName, name)}
        description={confirming ? text.offerConfirmDetail(name) : text.offerOwnershipDetail(name)}
        closeLabel={closeLabel}
        dismissLocked={state.busy}
        busy={state.busy}
        initialFocus={cancelRef}
        focusFallback={target.focusTarget}
        returnFocus={() => !succeeded.current}
        contentProps={{ "data-tone": "danger", "data-offer-step": state.step }}
        feedback={
          state.failure === null ? null : (
            <p data-scope="dialog" data-part="feedback-notice" data-tone="danger"
              className="hub-has-scope hub-scope-dialog hub-has-part hub-part-feedback-notice"
            >
              {state.failure}
            </p>
          )
        }
        footer={
          <>
            <div data-scope="dialog" data-part="footer-secondary"
              className="hub-has-scope hub-scope-dialog hub-has-part hub-part-footer-secondary"
            >
              <HubButton
                ref={cancelRef}
                type="button"
                variant="secondary"
                disabled={state.busy}
                data-least-destructive=""
                onClick={onClose}
              >
                {cancelLabel}
              </HubButton>
            </div>
            {confirming ? (
              <HubButton
                type="button"
                variant="danger"
                state={Boolean(state.busy) ? "busy" : "idle"}
                disabled={!ready && !state.busy}
                onClick={() => void offer()}
              >
                {text.offerOwnership}
              </HubButton>
            ) : (
              <HubButton type="button" variant="danger" onClick={() => dispatch({ kind: "continue" })}>
                {text.offerContinue}
              </HubButton>
            )}
          </>
        }
      >
        <AccountIdentity accountId={accountId} spaceId={spaceId} />
        {!confirming && (
          <p data-scope="space-offer" data-part="invite-warning" data-type="caption"
            className="hub-has-scope hub-scope-space-offer hub-has-part hub-part-invite-warning"
          >
            {text.offerInviteWarning}
          </p>
        )}
        {confirming && (
          <div data-scope="space-offer" data-part="type"
            className="hub-has-scope hub-scope-space-offer hub-has-part hub-part-type"
          >
            <label htmlFor={fieldId} data-scope="space-offer" data-part="prompt"
              className="hub-has-scope hub-scope-space-offer hub-has-part hub-part-prompt"
            >
              {text.offerTypeBefore(kind)}{" "}
              <q data-scope="space-offer" data-part="chip" data-user-text=""
                className="hub-has-scope hub-scope-space-offer hub-has-part hub-part-chip"
              >
                {expected}
              </q>{" "}
              {text.offerTypeAfter(kind)}
            </label>
            <HubTextField
              ref={fieldRef}
              id={fieldId}
              value={state.typed}
              autoComplete="off"
              spellCheck={false}
              disabled={state.busy}
              onChange={(event) => dispatch({ kind: "type", value: event.target.value })}
              onKeyDown={(event) => {
                if (event.key === "Enter" && ready) {
                  event.preventDefault();
                  void offer();
                }
              }}
            />
          </div>
        )}
      </HubDialog>
      {password.prompt}
    </>
  );
}

export interface ScopedOwnershipOffer {
  /** Opens the dialog for one member; `focusTarget` as `OfferTarget` has it. */
  start(accountId: string, name: string, focusTarget: () => HTMLElement | null): void;
  /** The dialog, which the caller renders. */
  dialog: ReactNode;
}

/**
 * Starts ownership offers of `spaceId` (`ScopedOfferDialog`). The role list
 * (which carries the open offers), the member rows, the Space list and the
 * moderation standing are read again once the backend confirms, so the
 * offered row and every Owner badge follow.
 */
export function useScopedOwnershipOffer(spaceId: string, spaceName: string): ScopedOwnershipOffer {
  const [target, setTarget] = useState<OfferTarget | null>(null);
  const start = useCallback(
    (accountId: string, name: string, focusTarget: () => HTMLElement | null) => {
      setTarget({ spaceId, spaceName, accountId, name, focusTarget });
    },
    [spaceId, spaceName],
  );
  const close = useCallback(() => setTarget(null), []);
  return { start, dialog: <ScopedOfferDialog target={target} onClose={close} /> };
}
