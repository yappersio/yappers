import { LayoutPanelTop, MessageCircle, UserRound } from "lucide-react";
import { useEffect, useRef, type RefObject } from "react";
import { Link, Navigate, useParams } from "react-router";

import {
  buildConversationRoute,
  buildMessagesCanvasRoute,
  buildMessagesClassicRoute,
  productLocationState,
  productRoutePaths,
} from "../../app/router/routeDescriptors";
import type { AppSnapshot, ContactSnapshot } from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { shortId } from "../../shared/format/shortId";
import { HubIconButton } from "../../shared/ui/primitive/HubButton";
import { useUiLayoutStore } from "../../state/layout/uiLayoutStore";
import { useUtilityStore } from "../../state/utility/utilityStore";
import { ConversationPanel } from "./ConversationPanel";
import { MessagesViewRail } from "./MessagesViewRail";
import { CanvasViewport } from "./canvas/CanvasViewport";
import { conversationEligibility } from "./messagesModel";

export function MessagesRoute({
  view,
  accountId,
  contacts,
  canonicalRevision,
  onSnapshot,
}: {
  view: "bare" | "classic" | "canvas";
  accountId: string;
  contacts: ContactSnapshot[];
  canonicalRevision: number;
  onSnapshot(snapshot: AppSnapshot): void;
}) {
  const { messages } = useI18n();
  const { peerAccountId, canvasId } = useParams<{
    peerAccountId?: string;
    canvasId?: string;
  }>();
  const document = useUiLayoutStore((state) => state.document);
  const setDestination = useUiLayoutStore(
    (state) => state.setMessagesDestination,
  );
  const rememberClassicAccount = useUiLayoutStore(
    (state) => state.rememberClassicAccount,
  );
  const headingRef = useRef<HTMLHeadingElement>(null);
  const openInspector = useUtilityStore((state) => state.openInspector);
  const acceptedIds = new Set(
    contacts
      .filter((contact) => contact.state === "accepted")
      .map((contact) => contact.accountId),
  );
  const canvas =
    view === "canvas" && canvasId !== undefined
      ? document?.messages.canvases[canvasId]
      : undefined;
  const routeKey =
    view === "classic"
      ? `classic:${peerAccountId ?? ""}`
      : view === "canvas"
        ? `canvas:${canvasId ?? ""}`
        : "bare";

  useEffect(() => {
    headingRef.current?.focus({ preventScroll: true });
  }, [routeKey]);

  useEffect(() => {
    if (document?.accountId !== accountId) return;
    if (view === "classic") {
      void setDestination({ type: "classic" });
      if (peerAccountId !== undefined && acceptedIds.has(peerAccountId)) {
        void rememberClassicAccount(peerAccountId);
      }
    } else if (view === "canvas" && canvasId !== undefined && canvas !== undefined) {
      void setDestination({ type: "canvas", canvasId });
    }
  }, [
    accountId,
    canvas,
    canvasId,
    document,
    peerAccountId,
    rememberClassicAccount,
    setDestination,
    view,
  ]);

  if (document === null || document.accountId !== accountId) return null;

  if (view === "bare") {
    const destination = document.messages.lastDestination;
    if (
      destination.type === "canvas" &&
      document.messages.canvases[destination.canvasId] !== undefined
    ) {
      return (
        <Navigate
          replace
          to={buildMessagesCanvasRoute(destination.canvasId)}
          state={productLocationState(accountId)}
        />
      );
    }
    const lastAccountId = document.messages.classic.lastAccountId;
    return (
      <Navigate
        replace
        to={buildMessagesClassicRoute(
          lastAccountId !== null && acceptedIds.has(lastAccountId)
            ? lastAccountId
            : null,
        )}
        state={productLocationState(accountId)}
      />
    );
  }

  if (view === "canvas") {
    if (canvasId === undefined || canvas === undefined) {
      return (
        <Navigate
          replace
          to={buildMessagesClassicRoute(null)}
          state={productLocationState(accountId)}
        />
      );
    }
    return (
      <div className="messages-workspace">
        <MessagesViewRail
          accountId={accountId}
          active={{ type: "canvas", canvasId }}
        />
        <section
          className="messages-route messages-canvas-empty"
          aria-labelledby="messages-heading"
        >
          <header className="messages-route-header">
            <LayoutPanelTop aria-hidden="true" size={22} />
            <div>
              <span>{messages.messages.canvasTitle}</span>
              <h1 id="messages-heading" ref={headingRef} tabIndex={-1}>
                {canvas.name}
              </h1>
              <p>{messages.messages.canvasBlankDetail}</p>
            </div>
          </header>
          <CanvasViewport
            accountId={accountId}
            canvasId={canvasId}
            canvas={canvas}
            contacts={contacts}
            canonicalRevision={canonicalRevision}
            onSnapshot={onSnapshot}
          />
        </section>
      </div>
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

  return (
    <div className="messages-workspace">
      <MessagesViewRail accountId={accountId} active={{ type: "classic" }} />
      {eligibility.kind === "selection" ? (
        <section
          className="messages-route messages-selection"
          aria-labelledby="messages-heading"
        >
          <header className="messages-route-header">
            <div>
              <span>{messages.messages.classicTitle}</span>
              <h1 id="messages-heading" ref={headingRef} tabIndex={-1}>
                {messages.messages.choosePerson}
              </h1>
              <p>{messages.messages.choosePersonDetail}</p>
            </div>
          </header>
          {eligibility.accepted.length === 0 ? (
            <p className="messages-empty">
              {messages.messages.noAcceptedPeople}
            </p>
          ) : (
            <ul className="messages-contact-list">
              {eligibility.accepted.map((contact) => {
                const name =
                  contact.profile?.displayName ?? shortId(contact.accountId);
                return (
                  <li key={contact.accountId}>
                    <Link
                      to={buildConversationRoute(contact.accountId)}
                      state={productLocationState(accountId)}
                      aria-label={messages.messages.openConversation(name)}
                    >
                      <UserRound aria-hidden="true" size={18} />
                      <span>{name}</span>
                      <MessageCircle aria-hidden="true" size={17} />
                    </Link>
                  </li>
                );
              })}
            </ul>
          )}
        </section>
      ) : (
        <ClassicConversation
          accountId={accountId}
          canonicalRevision={canonicalRevision}
          contact={eligibility.contact}
          headingRef={headingRef}
          onSnapshot={onSnapshot}
          onOpenProfile={() =>
            void openInspector({
              kind: "conversation-profile",
              target: {
                accountId,
                peerAccountId: eligibility.contact.accountId,
              },
              origin: "conversation-profile-trigger",
            })
          }
        />
      )}
    </div>
  );
}

function ClassicConversation({
  accountId,
  canonicalRevision,
  contact,
  headingRef,
  onSnapshot,
  onOpenProfile,
}: {
  accountId: string;
  canonicalRevision: number;
  contact: ContactSnapshot;
  headingRef: RefObject<HTMLHeadingElement | null>;
  onSnapshot(snapshot: AppSnapshot): void;
  onOpenProfile(): void;
}) {
  const { messages } = useI18n();
  const name = contact.profile?.displayName ?? shortId(contact.accountId);
  return (
    <section
      className="messages-route messages-conversation"
      aria-labelledby="messages-heading"
      data-peer-account-id={contact.accountId}
    >
      <header className="messages-route-header">
        <UserRound aria-hidden="true" size={22} />
        <div>
          <span>{messages.messages.classicTitle}</span>
          <h1 id="messages-heading" ref={headingRef} tabIndex={-1}>
            {messages.messages.conversationWith(name)}
          </h1>
          <p>{messages.messages.localHistoryNotice}</p>
        </div>
        <HubIconButton
          type="button"
          className="message-profile-trigger"
          label={messages.messages.openProfile(name)}
          data-focus-origin="conversation-profile-trigger"
          onClick={onOpenProfile}
        >
          <UserRound aria-hidden="true" size={18} />
        </HubIconButton>
      </header>
      <ConversationPanel
        accountId={accountId}
        contact={contact}
        canonicalRevision={canonicalRevision}
        onSnapshot={onSnapshot}
      />
    </section>
  );
}
