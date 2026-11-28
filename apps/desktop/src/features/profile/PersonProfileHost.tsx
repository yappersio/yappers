import { X } from "lucide-react";
import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useId,
  useLayoutEffect,
  useRef,
  useState,
  type ReactNode,
} from "react";
import { createPortal } from "react-dom";

import type { ContactSnapshot } from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { playMorph, useHubFloating } from "../../shared/ui/overlay/useHubFloating";
import { useLayer } from "../../shared/ui/overlay/layerStack";
import { useLayerRoot } from "../../shared/ui/overlay/useLayerRoot";
import { canonicalStore, useCanonicalStore } from "../../state/canonical/canonicalStore";

import {
  openPersonProfile,
  PersonProfileCard,
  usePersonProfileActions,
  usePersonProfileDetails,
} from "./PersonProfileModal";

/** Opens `peerAccountId`'s profile out of the control that was pressed; no profile for nobody. */
type OpenPersonProfile = (
  peerAccountId: string,
  anchor?: HTMLElement | null,
  spaceId?: string,
) => void;

const PersonProfileHostContext = createContext<OpenPersonProfile | null>(null);

/**
 * The app's one person-profile host: a profile opens as the non-modal popover `anchor` names, so a
 * message author or a call participant can be looked up without leaving the conversation or ending
 * the call. Phones keep the sheet/dialog the rest of the product uses; Workspace author and
 * recipient triggers use this same host.
 */
export function usePersonProfileHost(): OpenPersonProfile | null {
  return useContext(PersonProfileHostContext);
}

export function PersonProfileProvider({
  accountId,
  children,
}: {
  accountId: string;
  children: ReactNode;
}) {
  const [target, setTarget] = useState<{
    peerId: string; anchor: HTMLElement | null; spaceId?: string;
  } | null>(null);
  const open = useCallback<OpenPersonProfile>(
    (peerAccountId, anchor, spaceId) => {
      if (peerAccountId.trim().length === 0) return;
      const load = canonicalStore.getState().loadState;
      if (
        load.kind !== "ready" ||
        load.snapshot.account.state !== "ready" ||
        load.snapshot.account.accountId !== accountId
      ) {
        return;
      }
      // The reader's own name keeps its established profile editor, and phones keep their dialog.
      if (peerAccountId === accountId || isMobileRuntime()) {
        openPersonProfile(peerAccountId, spaceId);
        return;
      }
      setTarget({
        peerId: peerAccountId,
        spaceId,
        anchor:
          anchor ??
          (document.activeElement instanceof HTMLElement ? document.activeElement : null),
      });
    },
    [accountId],
  );
  useEffect(() => setTarget(null), [accountId]);

  return (
    <PersonProfileHostContext.Provider value={open}>
      {children}
      {target !== null && (
        <PersonProfilePopover
          accountId={accountId}
          peerId={target.peerId}
          spaceId={target.spaceId}
          anchor={target.anchor}
          onClose={() => setTarget(null)}
        />
      )}
    </PersonProfileHostContext.Provider>
  );
}

/**
 * One profile popover, anchored to the pressed avatar or name and portaled into the floating layer.
 * It is not modal: Escape and an outside press close it, the opener keeps its place underneath, and
 * focus returns to it when the popover goes (design-system 6.25, 7.2).
 */
const NO_CONTACTS: readonly ContactSnapshot[] = [];

function PersonProfilePopover({
  accountId,
  peerId,
  spaceId,
  anchor,
  onClose,
}: {
  accountId: string;
  peerId: string;
  spaceId?: string;
  anchor: HTMLElement | null;
  onClose(): void;
}) {
  const { messages } = useI18n();
  const contacts = useCanonicalStore((state) =>
    state.loadState.kind === "ready" && state.loadState.snapshot.account.state === "ready"
      ? state.loadState.snapshot.account.contacts
      : NO_CONTACTS,
  );
  const layer = useLayerRoot("floating");
  const content = useRef<HTMLElement>(null);
  const titleId = useId();
  const [open, setOpen] = useState(true);
  const close = useCallback(() => setOpen(false), []);
  useEffect(() => setOpen(true), [peerId, anchor]);
  const floating = useHubFloating("popover", {
    open,
    onOpenChange: setOpen,
    placement: "bottom-start",
  });
  useLayoutEffect(() => {
    floating.refs.setReference(anchor);
  }, [anchor, floating.refs]);
  useEffect(() => {
    if (!open && !floating.mounted) onClose();
  }, [open, floating.mounted, onClose]);
  useLayer(floating.mounted, {
    closing: !open,
    kind: "popover",
    modal: false,
    element: () => content.current,
    inside: (node) => anchor?.contains(node) ?? false,
    onDismiss: close,
    opener: anchor,
    returnFocus: true,
  });
  useLayoutEffect(() => {
    if (!open || !floating.isPositioned) return;
    if (content.current && anchor) playMorph(content.current, anchor.getBoundingClientRect());
    content.current?.focus({ preventScroll: true });
  }, [anchor, peerId, open, floating.isPositioned]);

  const contact = contacts.find((candidate) => candidate.accountId === peerId) ?? null;
  const { name } = usePersonProfileDetails(accountId, peerId, contact);
  const actions = usePersonProfileActions({
    accountId,
    peerAccountId: peerId,
    name,
    contact,
    spaceId,
    onClose: close,
  });
  const node = (
    <div {...floating.positionerProps} data-scope="popover" data-part="positioner"
      className="hub-has-scope hub-scope-popover hub-has-part hub-part-positioner"
    >
      <section
        ref={content}
        role="dialog"
        aria-labelledby={titleId}
        tabIndex={-1}
        data-scope="popover"
        data-part="content"
        data-size="md"
        data-status={floating.status}
        data-side={floating.side}
        data-person-profile=""
        data-profile-account-id={peerId}
        className="person-profile-popover hub-has-scope hub-scope-popover hub-has-part hub-part-content"
      >
        <button type="button" className="person-profile-popover-close"
          aria-label={messages.common.close} onClick={close}>
          <X size={16} aria-hidden="true" />
        </button>
        <PersonProfileCard
          accountId={accountId}
          peerAccountId={peerId}
          contact={contact}
          titleId={titleId}
          placement="popover"
          spaceId={spaceId}
        />
        {actions}
      </section>
    </div>
  );
  return layer === null ? node : createPortal(node, layer);
}
