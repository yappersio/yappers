import { anatomyProps } from "../../shared/ui/anatomy";
import { Users } from "lucide-react";
import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
  type RefObject,
} from "react";
import { Link, Navigate, useNavigate, useParams } from "react-router";

import {
  buildConversationRoute,
  buildMessagesClassicRoute,
  productLocationState,
  productRoutePaths,
} from "../../app/router/routeDescriptors";
import { ContextSlot, StageHeaderSlot, useContextColumn } from "../../app/shell/RegionSlots";
import { registerShortcut } from "../../app/shell/shortcuts";
import { usePeerTravel } from "../../app/shell/spaceTravel";
import type { AppSnapshot, ContactSnapshot } from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { friendName } from "../people/personName";
import { HubAvatar } from "../../shared/ui/primitive/HubAvatar";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubEmptyState } from "../../shared/ui/primitive/HubEmptyState";
import { useUiLayoutStore } from "../../state/layout/uiLayoutStore";
import { DmCallStageSlot } from "./calls/DmCallStage";
import { ConversationHeader } from "./ConversationHeader";
import { ConversationPanel } from "./ConversationPanel";
import { ConversationProfileDrawer } from "./ConversationProfileDrawer";
import { HistoryRequestDialogHost } from "./historyRequest/HistoryRequestDialogHost";
import { MessagesNav } from "./MessagesNav";
import { LockedChatGate } from "../chatLock/LockedChatGate";
import { useChatLockHides } from "../chatLock/chatLockStore";
import { DmSharedContent } from "./sharedContent/DmSharedContent";
import { panelReturnsToProfile, sharedPanelOpen, toggleSharedPanel } from "./sharedContextModel";
import { ScopedPinnedPanel } from "../scopedSpaces/ScopedPinnedPanel";
import { pinnedDirectMessages } from "../../bridge/backend";
import { showDmMessage } from "./dmJump";
import type { ScopedMessage } from "../../bridge/scopedMessageDto";
import { conversationEligibility } from "./messagesModel";

/**
 * What the context column shows (design-system 9.6): the conversation
 * profile by default, or the conversation's shared media, files and links
 * (test round 1, T23). Chats here draw the look's own style; a chat's
 * appearance belongs to the Workspace windows (`CanvasChatSurface`).
 */
type ContextView = { kind: "profile" } | { kind: "shared" } | { kind: "pins" };

const PROFILE: ContextView = { kind: "profile" };

export function MessagesRoute({
  view,
  accountId,
  contacts,
  canonicalRevision,
  onSnapshot,
}: {
  view: "bare" | "classic";
  accountId: string;
  contacts: ContactSnapshot[];
  canonicalRevision: number;
  onSnapshot(snapshot: AppSnapshot): void;
}) {
  const { messages } = useI18n();
  const text = messages.messages;
  const { peerAccountId } = useParams<{
    peerAccountId?: string;
  }>();
  // #173: a locked DM's route raises the gate while the session is closed and redraws the chat
  // the moment the gate passes.
  const lockedDm = useChatLockHides(peerAccountId ? `dm:${peerAccountId}` : null);
  const document = useUiLayoutStore((state) => state.document);
  const setDestination = useUiLayoutStore(
    (state) => state.setMessagesDestination,
  );
  const rememberClassicAccount = useUiLayoutStore(
    (state) => state.rememberClassicAccount,
  );
  const headingRef = useRef<HTMLHeadingElement>(null);
  const keyboard = useKeyboardModality();
  const [context, setContext] = useState<ContextView>(PROFILE);
  const acceptedIds = new Set(
    contacts
      .filter((contact) => contact.state === "accepted")
      .map((contact) => contact.accountId),
  );
  const viewKey = view;
  const routeKey =
    view === "classic" ? `classic:${peerAccountId ?? ""}` : viewKey;

  // Leaving the inbox view returns the column to the profile.
  const [contextView, setContextView] = useState(viewKey);
  if (contextView !== viewKey) {
    setContextView(viewKey);
    setContext(PROFILE);
  }

  // The shared panel is open only while the column shows it. Closed under it (the overlay
  // sheet's own close, a hidden docked column), the column returns to the profile, so the
  // header toggle never reads pressed with the panel out of sight. A panel opened while the
  // column was hidden keeps its place until the reveal lands; only a shown column closing
  // under it returns to the profile.
  const contextColumn = useContextColumn();
  const sharedOpen = sharedPanelOpen({
    shared: context.kind === "shared",
    columnShown: contextColumn.shown,
  });
  const pinsOpen = context.kind === "pins" && contextColumn.shown;
  const previousColumnShown = useRef(contextColumn.shown);
  useEffect(() => {
    const wasShown = previousColumnShown.current;
    previousColumnShown.current = contextColumn.shown;
    if (panelReturnsToProfile(wasShown, contextColumn.shown,
      context.kind === "shared" || context.kind === "pins")) {
      setContext(PROFILE);
    }
  }, [context.kind, contextColumn.shown]);
  // The column's toggle always opens the profile (test 0.0.1 #72): hiding the column ends a panel
  // that had replaced the profile (Appearance), so the next opening shows the profile again.
  const [columnWasShown, setColumnWasShown] = useState(contextColumn.shown);
  if (columnWasShown !== contextColumn.shown) {
    setColumnWasShown(contextColumn.shown);
    if (!contextColumn.shown && context.kind !== "profile") setContext(PROFILE);
  }

  // A keyboard navigation lands on the stage heading (8.3); a click leaves focus where it was.
  useEffect(() => {
    if (keyboard.current) headingRef.current?.focus({ preventScroll: true });
  }, [keyboard, routeKey]);

  useEffect(() => {
    if (document?.accountId !== accountId) return;
    if (view === "classic") {
      void setDestination({ type: "classic" });
      if (peerAccountId !== undefined && acceptedIds.has(peerAccountId)) {
        void rememberClassicAccount(peerAccountId);
      }

    }
    // `acceptedIds` is derived from `contacts` on every render.
  }, [accountId, document, peerAccountId, rememberClassicAccount, setDestination, view]);

  // The gate took the page: a panel or a phone drawer over the chat does not wait behind it.
  useEffect(() => {
    if (!lockedDm) return;
    setContext(PROFILE);
    if (isMobileRuntime() && contextColumn.shown) contextColumn.hide();
  }, [lockedDm]);

  const contextRef = useRef(context);
  contextRef.current = context;

  // The shared-content panel: the header's button and Ctrl+Shift+F open and close it, in a
  // conversation only.
  const columnRef = useRef(contextColumn);
  columnRef.current = contextColumn;
  const toggleShared = useCallback(() => {
    const next = toggleSharedPanel({
      shared: contextRef.current.kind === "shared",
      columnShown: columnRef.current.shown,
    });
    setContext(next.shared ? { kind: "shared" } : PROFILE);
    if (next.reveal) columnRef.current.reveal();
  }, []);
  const togglePins = useCallback(() => {
    const open = contextRef.current.kind !== "pins";
    setContext(open ? { kind: "pins" } : PROFILE);
    if (open) columnRef.current.reveal();
  }, []);
  // Back (or Escape) in the panel returns the column to the profile. The Back button leaves with
  // the panel, so focus that fell to the page returns to the header toggle.
  const backFromShared = useCallback(() => {
    setContext(PROFILE);
    window.requestAnimationFrame(() => {
      const active = window.document.activeElement;
      if (active !== null && active !== window.document.body) return;
      window.document
        .querySelector<HTMLElement>('[data-tool="shared"] button')
        ?.focus({ preventScroll: true });
    });
  }, []);
  const inConversation = view === "classic" && peerAccountId !== undefined && acceptedIds.has(peerAccountId);
  const sharedAvailable = inConversation && !lockedDm;
  const sharedAvailableRef = useRef(sharedAvailable);
  sharedAvailableRef.current = sharedAvailable;
  useEffect(
    () =>
      registerShortcut({
        id: "sharedContent",
        scope: "route",
        keys: [{ key: "f", ctrl: true, shift: true }],
        editable: true,
        run: () => {
          if (!sharedAvailableRef.current) return false;
          toggleShared();
          return true;
        },
      }),
    [toggleShared],
  );

  if (document === null || document.accountId !== accountId) return null;

  if (view === "bare") {
    const lastAccountId = document.messages.classic.lastAccountId;
    return (
      <Navigate
        replace
        to={buildMessagesClassicRoute(
          lastAccountId !== null && acceptedIds.has(lastAccountId) ? lastAccountId : null,
        )}
        state={productLocationState(accountId)}
      />
    );
  }

  const eligibility = conversationEligibility(contacts, peerAccountId);
  if (eligibility.kind === "ineligible") {
    return (
      <Navigate
        to={productRoutePaths.people}
        replace
        state={productLocationState(accountId)}
      />
    );
  }

  if (eligibility.kind === "selection") {
    return (
      <>
        <MessagesNav accountId={accountId} contacts={contacts} active={{ type: "classic", peerAccountId: null }} />
        <StageHeaderSlot>
          <div data-scope="messages-header" data-part="root" data-view="chooser" className="hub-has-scope hub-scope-messages-header hub-has-part hub-part-root">
            <h1
              ref={headingRef}
              id="messages-heading"
              tabIndex={-1}
              data-stage-heading=""
              data-scope="messages-header"
              data-part="title"
              data-type="channel-title" className="hub-has-scope hub-scope-messages-header hub-has-part hub-part-title"
            >
              {text.directMessages}
            </h1>
          </div>
        </StageHeaderSlot>
        <ViewSurface>
          <Chooser accountId={accountId} accepted={eligibility.accepted} />
        </ViewSurface>
      </>
    );
  }

  const contact = eligibility.contact;
  if (lockedDm) {
    return (
      <>
        <MessagesNav
          accountId={accountId}
          contacts={contacts}
          active={{ type: "classic", peerAccountId: contact.accountId }}
        />
        <ViewSurface>
          <LockedChatGate chat={`dm:${contact.accountId}`} name={friendName(contact, messages)} />
        </ViewSurface>
      </>
    );
  }
  return (
    <>
      <MessagesNav
        accountId={accountId}
        contacts={contacts}
        active={{ type: "classic", peerAccountId: contact.accountId }}
      />
      <StageHeaderSlot>
        <ConversationHeader
          accountId={accountId}
          contact={contact}
          headingRef={headingRef}
          sharedOpen={sharedOpen}
          pinsOpen={pinsOpen}
          onTogglePins={togglePins}
          onShowProfile={() => {
            setContext(PROFILE);
            if (isMobileRuntime()) contextColumn.reveal();
            else revealContextColumn();
          }}
          onToggleShared={toggleShared}
        />
      </StageHeaderSlot>
      <ViewSurface>
        <DmCallStageSlot accountId={accountId} peerAccountId={contact.accountId} />
        <ConversationPanel
          accountId={accountId}
          contact={contact}
          canonicalRevision={canonicalRevision}
          onSnapshot={onSnapshot}
          placement="stage"
        />
      </ViewSurface>
      {context.kind === "pins" ? (
        <PinnedContext accountId={accountId} contact={contact} onBack={() => setContext(PROFILE)} />
      ) : context.kind === "shared" ? (
        <SharedContext accountId={accountId} contact={contact} onBack={backFromShared} />
      ) : (
        <ProfileContext accountId={accountId} contact={contact} onSnapshot={onSnapshot} />
      )}
      <HistoryRequestDialogHost />
    </>
  );
}

/** #142: the conversation's shared pinned list in the context column. */
function PinnedContext({
  accountId,
  contact,
  onBack,
}: {
  accountId: string;
  contact: ContactSnapshot;
  onBack(): void;
}) {
  const { messages } = useI18n();
  const text = messages.messages;
  const name = friendName(contact, messages);
  const naming = useMemo(
    () => ({
      localAccountId: accountId,
      localName: "",
      youLabel: messages.voice.you,
      contacts: [],
      memberNames: new Map([[contact.accountId, name]]),
    }),
    [accountId, contact.accountId, messages.voice.you, name],
  );
  return (
    <ContextSlot title={text.pinnedOpen}>
      <ScopedPinnedPanel
        spaceId={accountId}
        channelId={contact.accountId}
        channelName={name}
        pinnedCount={0}
        naming={naming}
        onClose={onBack}
        onJump={async (deliveryId) => {
          const outcome = await showDmMessage(accountId, contact.accountId, deliveryId);
          return outcome === "shown" ? "loaded" : outcome;
        }}
        source={{
          title: text.pinnedOpen,
          listLabel: text.pinnedOpen,
          empty: text.pinnedEmpty,
          loading: text.pinnedLoading,
          errorTitle: text.pinnedErrorTitle,
          more: text.pinnedMore,
          moreFailed: text.pinnedErrorTitle,
          load: async (before) => {
            const page = await pinnedDirectMessages(contact.accountId, before ?? null);
            const messages: ScopedMessage[] = page.messages.map((message) => ({
              messageId: message.deliveryId,
              createOperationId: message.deliveryId,
              authorAccountId:
                message.direction === "incoming" ? contact.accountId : accountId,
              authorDeviceId: "",
              createdAtMs: message.createdAtMs,
              edited: message.editedAtMs != null,
              content: { kind: "available", text: message.text, attachments: [] },
              delivery: null,
              reactions: [],
              pinned: true,
              blockedAuthor: false,
              replyTo: null,
            }));
            return { messages, nextCursor: page.nextCursor };
          },
        }}
      />
    </ContextSlot>
  );
}

/** The conversation's shared media, files and links in the context column. */
function SharedContext({
  accountId,
  contact,
  onBack,
}: {
  accountId: string;
  contact: ContactSnapshot;
  onBack(): void;
}) {
  const { messages } = useI18n();
  const name = friendName(contact, messages);
  return (
    <ContextSlot title={messages.sharedContent.titleDm(name)} titleName={name}>
      <DmSharedContent accountId={accountId} peerAccountId={contact.accountId} peerName={name} onBack={onBack} />
    </ContextSlot>
  );
}

/** The conversation profile in the context column. */
function ProfileContext({
  accountId,
  contact,
  onSnapshot,
}: {
  accountId: string;
  contact: ContactSnapshot;
  onSnapshot(snapshot: AppSnapshot): void;
}) {
  const { messages } = useI18n();
  return (
    <ContextSlot title={messages.messages.profileEyebrow}>
      <ConversationProfileDrawer
        accountId={accountId}
        contact={contact}
        target={{ accountId, peerAccountId: contact.accountId }}
        sessionId={0}
        onSnapshot={onSnapshot}
      />
    </ContextSlot>
  );
}

/** The view's surface on the stage: the conversation (or the chooser), a call above it. */
function ViewSurface({ children }: { children: ReactNode }) {
  return (
    <section
      {...anatomyProps("section", {
        "data-scope": "messages-surface",
        "data-part": "root",
        "data-view": "classic",
        "aria-labelledby": "messages-heading",
      })}
    >
      {children}
    </section>
  );
}

/**
 * The classic view with nobody picked (design-system 10.9): "Pick someone
 * to talk to" with accepted friends as cards (each opens with the peer
 * portal), or, with no accepted friends, the way to People.
 */
function Chooser({
  accountId,
  accepted,
}: {
  accountId: string;
  accepted: readonly ContactSnapshot[];
}) {
  const { messages } = useI18n();
  const text = messages.messages;
  const peerTravel = usePeerTravel();
  const navigate = useNavigate();
  if (accepted.length === 0) {
    return (
      <div data-scope="messages-chooser" data-part="root" data-state="empty" className="hub-has-scope hub-scope-messages-chooser hub-has-part hub-part-root">
        <HubEmptyState
          kind="no-friends"
          size="page"
          title={text.noAcceptedPeopleTitle}
          description={text.noAcceptedPeople}
          actions={
            <HubButton
              type="button"
              variant="primary"
              icon={<Users aria-hidden="true" />}
              onClick={() =>
                void navigate(productRoutePaths.people, {
                  state: productLocationState(accountId),
                })
              }
            >
              {text.goToPeople}
            </HubButton>
          }
        />
      </div>
    );
  }
  return (
    <div data-scope="messages-chooser" data-part="root" className="hub-has-scope hub-scope-messages-chooser hub-has-part hub-part-root">
      <HubEmptyState
        kind="no-messages-dm"
        size="panel"
        title={text.choosePerson}
      />
      <ul data-scope="messages-chooser" data-part="cards" aria-label={text.choosePerson} className="hub-has-scope hub-scope-messages-chooser hub-has-part hub-part-cards">
        {accepted.map((contact) => {
          const name = friendName(contact, messages);
          const status = contact.profile?.status ?? null;
          return (
            <li key={contact.accountId} data-scope="messages-chooser" data-part="card-item" className="hub-has-scope hub-scope-messages-chooser hub-has-part hub-part-card-item">
              <Link
                to={buildConversationRoute(contact.accountId)}
                state={productLocationState(accountId)}
                data-scope="messages-chooser"
                data-part="card"
                onClick={(event) => {
                  if (event.button !== 0 || event.metaKey || event.ctrlKey || event.shiftKey) return;
                  event.preventDefault();
                  peerTravel({
                    peerAccountId: contact.accountId,
                    origin: event.currentTarget.getBoundingClientRect(),
                    keyboard: event.detail === 0,
                  });
                }} className="hub-has-scope hub-scope-messages-chooser hub-has-part hub-part-card"
              >
                <HubAvatar seed={contact.accountId} name={name} size="xl" standalone={false} />
                <span data-scope="messages-chooser" data-part="card-name" data-type="author" data-user-text="" className="hub-has-scope hub-scope-messages-chooser hub-has-part hub-part-card-name">
                  {name}
                </span>
                <span data-scope="messages-chooser" data-part="card-status" data-type="caption" dir="auto" className="hub-has-scope hub-scope-messages-chooser hub-has-part hub-part-card-status">
                  {status !== null && status.length > 0 ? status : text.openConversationShort}
                </span>
              </Link>
            </li>
          );
        })}
      </ul>
    </div>
  );
}

/** Whether the latest input was the keyboard (a route change then moves focus to the stage heading, 8.3). */
function useKeyboardModality(): RefObject<boolean> {
  const keyboard = useRef(false);
  useEffect(() => {
    const onKey = () => {
      keyboard.current = true;
    };
    const onPointer = () => {
      keyboard.current = false;
    };
    window.addEventListener("keydown", onKey, { capture: true });
    window.addEventListener("pointerdown", onPointer, { capture: true });
    return () => {
      window.removeEventListener("keydown", onKey, { capture: true });
      window.removeEventListener("pointerdown", onPointer, { capture: true });
    };
  }, []);
  return keyboard;
}

/**
 * Shows the context column when the user asks for its content (the
 * profile button) while they had hidden it: presses the
 * shell's own toggle, the one control that owns that state. Runs after the
 * route's context slot has registered.
 */
function revealContextColumn() {
  window.requestAnimationFrame(() => {
    const toggle = window.document.querySelector<HTMLElement>(
      '[data-shell-part="context-toggle"]',
    );
    if (toggle !== null && toggle.getAttribute("aria-pressed") === "false") toggle.click();
  });
}
