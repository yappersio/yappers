import { anatomyProps } from "../../shared/ui/anatomy";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { Paintbrush, Users } from "lucide-react";
import {
  useCallback,
  useEffect,
  useRef,
  useState,
  type ReactNode,
  type RefObject,
} from "react";
import { Link, Navigate, useNavigate, useParams } from "react-router";

import {
  buildConversationRoute,
  buildMessagesCanvasRoute,
  buildMessagesClassicRoute,
  productLocationState,
  productRoutePaths,
} from "../../app/router/routeDescriptors";
import { ContextSlot, StageHeaderSlot, useContextColumn } from "../../app/shell/RegionSlots";
import { registerShortcut } from "../../app/shell/shortcuts";
import { usePeerTravel } from "../../app/shell/spaceTravel";
import type { AppSnapshot, ContactSnapshot } from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { shortId } from "../../shared/format/shortId";
import { userTextLang } from "../../shared/theme/userTextLang";
import { HubAvatar } from "../../shared/ui/primitive/HubAvatar";
import { HubButton, HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubEmptyState } from "../../shared/ui/primitive/HubEmptyState";
import type {
  AppearanceConfig,
  MessagesAppearanceTarget,
} from "../../state/layout/appearanceSchema";
import { useUiLayoutStore } from "../../state/layout/uiLayoutStore";
import { DmCallStageSlot } from "./calls/DmCallStage";
import { ConversationHeader } from "./ConversationHeader";
import { ConversationPanel } from "./ConversationPanel";
import { ConversationProfileDrawer } from "./ConversationProfileDrawer";
import { MessagesNav } from "./MessagesNav";
import { CanvasViewport } from "./canvas/CanvasViewport";
import {
  canvasFocusedPeer,
  canvasSharedContact,
  type CanvasFocusReport,
} from "./canvas/canvasSharedTarget";
import { DmSharedContent } from "./sharedContent/DmSharedContent";
import { sharedPanelOpen, toggleSharedPanel } from "./sharedContextModel";
import { conversationEligibility } from "./messagesModel";
import { resolveAppearance } from "./appearance/appearanceResolver";
import {
  AppearanceSurfaceProvider,
  appearanceAttributes,
  useAppearanceSurface,
  type AppearanceSurfaceScope,
} from "./appearance/appearancePresentation";
import { ManagedBackgroundLayer } from "./appearance/ManagedBackgroundLayer";
import {
  MessagesAppearanceInspector,
  allocateAppearanceSessionId,
} from "./appearance/MessagesAppearanceInspector";

/**
 * What the context column shows (design-system 9.6): the conversation
 * profile by default, the conversation's shared media, files and links
 * (test round 1, T23), or the appearance inspector of one view -- the
 * classic view, the Canvas ("canvas") or one of its panels (a panel id).
 */
type ContextView =
  | { kind: "profile" }
  | { kind: "shared" }
  | {
      kind: "appearance";
      key: string;
      target: MessagesAppearanceTarget;
      sessionId: number;
      trigger: HTMLElement | null;
    };

const PROFILE: ContextView = { kind: "profile" };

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
  const text = messages.messages;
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
  const commitAppearance = useUiLayoutStore((state) => state.commitAppearance);
  const headingRef = useRef<HTMLHeadingElement>(null);
  const keyboard = useKeyboardModality();
  const [context, setContext] = useState<ContextView>(PROFILE);
  // Whose panel the Canvas presents in focus, as its viewport reports it.
  const [canvasFocus, setCanvasFocus] = useState<CanvasFocusReport | null>(null);
  const acceptedIds = new Set(
    contacts
      .filter((contact) => contact.state === "accepted")
      .map((contact) => contact.accountId),
  );
  const canvas =
    view === "canvas" && canvasId !== undefined
      ? document?.messages.canvases[canvasId]
      : undefined;
  const viewKey =
    view === "canvas" ? `canvas:${canvasId ?? ""}` : view === "classic" ? "classic" : "bare";
  const routeKey =
    view === "classic" ? `classic:${peerAccountId ?? ""}` : viewKey;

  // A Canvas and the classic view each keep their own context: leaving one
  // closes an open appearance inspector.
  const [contextView, setContextView] = useState(viewKey);
  if (contextView !== viewKey) {
    setContextView(viewKey);
    setContext(PROFILE);
  }

  // A Canvas's shared content is its focused person's: another focused person retargets the
  // panel (keyed by account and person below), and none, or one no longer a friend, closes it.
  const canvasPeer =
    view === "canvas" ? canvasFocusedPeer(canvasFocus, accountId, canvasId) : null;
  const canvasShared = canvasSharedContact(contacts, canvasPeer);
  if (view === "canvas" && context.kind === "shared" && canvasShared === undefined) {
    setContext(PROFILE);
  }

  // The shared panel is open only while the column shows it. Closed under it (the overlay
  // sheet's own close, a hidden docked column), the column returns to the profile, so the
  // header toggle never reads pressed with the panel out of sight.
  const contextColumn = useContextColumn();
  const sharedOpen = sharedPanelOpen({
    shared: context.kind === "shared",
    columnShown: contextColumn.shown,
  });
  if (context.kind === "shared" && !sharedOpen) {
    setContext(PROFILE);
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
    } else if (!isMobileRuntime() && view === "canvas" && canvasId !== undefined && canvas !== undefined) {
      void setDestination({ type: "canvas", canvasId });
    }
    // `acceptedIds` is derived from `contacts` on every render.
  }, [accountId, canvas, canvasId, document, peerAccountId, rememberClassicAccount, setDestination, view]);

  const contextRef = useRef(context);
  contextRef.current = context;
  const closeAppearance = useCallback(() => {
    const current = contextRef.current;
    setContext(PROFILE);
    // Focus returns to the control that opened the inspector.
    if (current.kind === "appearance" && current.trigger?.isConnected === true) {
      current.trigger.focus({ preventScroll: true });
    }
  }, []);

  // The shared-content panel: the header's button and Ctrl+Shift+F open and close it, in a
  // conversation or for a Canvas's focused person only.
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
  const sharedAvailable = inConversation || canvasShared !== undefined;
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

  const toggleAppearance = useCallback(
    (key: string, target: MessagesAppearanceTarget, trigger: HTMLElement) => {
      const current = contextRef.current;
      if (current.kind === "appearance" && current.key === key) {
        setContext(PROFILE);
        return;
      }
      setContext({
        kind: "appearance",
        key,
        target,
        sessionId: allocateAppearanceSessionId(),
        trigger,
      });
      // Only opening shows a hidden column; closing never toggles the shell's state.
      revealContextColumn();
    },
    [],
  );

  if (document === null || document.accountId !== accountId) return null;

  // Canvas is a desktop workspace in mobile v1, including restored destinations and direct links.
  if (isMobileRuntime() && view === "canvas") {
    return <Navigate replace to={buildMessagesClassicRoute(null)} state={productLocationState(accountId)} />;
  }

  if (view === "bare") {
    const destination = document.messages.lastDestination;
    if (
      !isMobileRuntime() && destination.type === "canvas" &&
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
          lastAccountId !== null && acceptedIds.has(lastAccountId) ? lastAccountId : null,
        )}
        state={productLocationState(accountId)}
      />
    );
  }

  const appearanceKey = context.kind === "appearance" ? context.key : null;
  const inspector =
    context.kind === "appearance" ? (
      <ContextSlot title={text.appearanceTitle}>
        <MessagesAppearanceInspector
          key={context.sessionId}
          document={document}
          sessionId={context.sessionId}
          target={context.target}
          onClose={closeAppearance}
        />
      </ContextSlot>
    ) : null;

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
    const canvasTarget: MessagesAppearanceTarget = { scope: "canvas", accountId, canvasId };
    const focusedContact =
      canvasPeer === null
        ? undefined
        : contacts.find((contact) => contact.accountId === canvasPeer);
    return (
      <>
        <MessagesNav accountId={accountId} document={document} contacts={contacts} active={{ type: "canvas", canvasId }} />
        <ViewSurface
          accountId={accountId}
          view="canvas"
          scope={{ scope: "canvas", accountId, canvasId }}
          appearance={resolveAppearance(canvas.appearance)}
          onRemoveBackground={() =>
            void commitAppearance(canvasTarget, {
              ...canvas.appearance,
              background: { kind: "none" },
            })
          }
        >
          <CanvasViewport
            accountId={accountId}
            canvasId={canvasId}
            canvas={canvas}
            contacts={contacts}
            canonicalRevision={canonicalRevision}
            onSnapshot={onSnapshot}
            headingRef={headingRef}
            appearanceTarget={appearanceKey}
            onToggleAppearance={(key, trigger) =>
              toggleAppearance(
                key,
                key === "canvas"
                  ? canvasTarget
                  : { scope: "panel", accountId, canvasId, panelId: key },
                trigger,
              )
            }
            shared={{
              open: sharedOpen,
              available: canvasShared !== undefined,
              onToggle: toggleShared,
            }}
            onFocusReport={setCanvasFocus}
          />
        </ViewSurface>
        {inspector ??
          (context.kind === "shared" && canvasShared !== undefined ? (
            <SharedContext
              key={`${accountId}:${canvasShared.accountId}`}
              accountId={accountId}
              contact={canvasShared}
              onBack={backFromShared}
            />
          ) : (
            focusedContact !== undefined && (
              <ProfileContext
                accountId={accountId}
                contact={focusedContact}
                onSnapshot={onSnapshot}
              />
            )
          ))}
      </>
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
  const classicTarget: MessagesAppearanceTarget = { scope: "classic", accountId };
  const classicAppearance = resolveAppearance(document.messages.classic.appearance);
  const classicSurface = (children: ReactNode) => (
    <ViewSurface
      accountId={accountId}
      view="classic"
      scope={{ scope: "classic", accountId }}
      appearance={classicAppearance}
      onRemoveBackground={() =>
        void commitAppearance(classicTarget, {
          ...document.messages.classic.appearance,
          background: { kind: "none" },
        })
      }
    >
      {children}
    </ViewSurface>
  );

  if (eligibility.kind === "selection") {
    return (
      <>
        <MessagesNav accountId={accountId} document={document} contacts={contacts} active={{ type: "classic", peerAccountId: null }} />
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
            <div data-scope="messages-header" data-part="actions" className="hub-has-scope hub-scope-messages-header hub-has-part hub-part-actions">
              <span data-scope="channel-header" data-part="tool" className="hub-has-scope hub-scope-channel-header hub-has-part hub-part-tool">
                <HubIconButton
                  size="md"
                  label={text.appearanceOpenClassic}
                  icon={<Paintbrush aria-hidden="true" />}
                  pressed={appearanceKey === "classic"}
                  data-focus-origin="messages-appearance-trigger"
                  onClick={(event) => toggleAppearance("classic", classicTarget, event.currentTarget)}
                />
              </span>
            </div>
          </div>
        </StageHeaderSlot>
        {classicSurface(<Chooser accountId={accountId} accepted={eligibility.accepted} />)}
        {inspector}
      </>
    );
  }

  const contact = eligibility.contact;
  return (
    <>
      <MessagesNav
        document={document}
        accountId={accountId}
        contacts={contacts}
        active={{ type: "classic", peerAccountId: contact.accountId }}
      />
      <StageHeaderSlot>
        <ConversationHeader
          accountId={accountId}
          contact={contact}
          headingRef={headingRef}
          appearanceOpen={appearanceKey === "classic"}
          sharedOpen={sharedOpen}
          onShowProfile={() => {
            setContext(PROFILE);
            revealContextColumn();
          }}
          onToggleShared={toggleShared}
          onToggleAppearance={(trigger) => toggleAppearance("classic", classicTarget, trigger)}
        />
      </StageHeaderSlot>
      <DmCallStageSlot accountId={accountId} peerAccountId={contact.accountId} />
      {classicSurface(
        <ConversationPanel
          accountId={accountId}
          contact={contact}
          canonicalRevision={canonicalRevision}
          onSnapshot={onSnapshot}
          placement="stage"
        />,
      )}
      {inspector ??
        (context.kind === "shared" ? (
          <SharedContext accountId={accountId} contact={contact} onBack={backFromShared} />
        ) : (
          <ProfileContext accountId={accountId} contact={contact} onSnapshot={onSnapshot} />
        ))}
    </>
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
  const name = contact.profile?.displayName ?? shortId(contact.accountId);
  return (
    <ContextSlot title={messages.sharedContent.titleDm(name)}>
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

/**
 * A view's surface on the stage: its appearance (material, frame, bubbles
 * as data attributes and CSS variables), its managed background behind the
 * content, and its registration for the inspector's live preview.
 */
function ViewSurface({
  accountId,
  view,
  scope,
  appearance,
  onRemoveBackground,
  children,
}: {
  accountId: string;
  view: "classic" | "canvas";
  scope: AppearanceSurfaceScope;
  appearance: AppearanceConfig;
  onRemoveBackground(): void;
  children: ReactNode;
}) {
  const surface = useAppearanceSurface(scope, appearance);
  return (
    <section
      ref={surface.ref}
      {...anatomyProps("section", {
"data-scope": "messages-surface",
"data-part": "root",
"data-view": view,
"aria-labelledby": "messages-heading",
...(appearanceAttributes(appearance))
})}
    >
      <AppearanceSurfaceProvider value={surface.context}>
        <ManagedBackgroundLayer
          accountId={accountId}
          background={appearance.background}
          onRemove={onRemoveBackground}
        />
      </AppearanceSurfaceProvider>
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
          const name = contact.profile?.displayName ?? shortId(contact.accountId);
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
                <span data-scope="messages-chooser" data-part="card-name" data-type="author" lang={userTextLang(name)} className="hub-has-scope hub-scope-messages-chooser hub-has-part hub-part-card-name">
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
 * profile or Appearance buttons) while they had hidden it: presses the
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
