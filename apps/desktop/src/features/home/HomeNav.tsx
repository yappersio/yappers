import { anatomyProps } from "../../shared/ui/anatomy";
import { useMemo, useRef, type MouseEvent } from "react";
import { Link } from "react-router";

import {
  productLocationState,
  productRoutePaths,
} from "../../app/router/routeDescriptors";
import { NavSlot } from "../../app/shell/RegionSlots";
import { useSpaceTravel, usePeerTravel } from "../../app/shell/spaceTravel";
import { spaceUnread } from "../../app/shell/switcherModel";
import { usePortalPrepare } from "../../app/shell/usePortalPrepare";
import type { ContactSnapshot } from "../../bridge/backend";
import {
  scopedChannelsKey,
  SCOPED_SPACE_LIST_KEY,
} from "../../features/scopedSpaces/scopedSpaceQueryRuntime";
import { useScopedSpaceQuery } from "../../features/scopedSpaces/scopedSpaceQueryStore";
import { useI18n } from "../../i18n/I18nProvider";
import type { MessageCatalog } from "../../i18n/types";
import { shortId } from "../../shared/format/shortId";
import type { PlaceRef } from "../../state/appearance/spaceArtStore";
import { userTextLang } from "../../shared/theme/userTextLang";
import { placeOfSpace } from "../../app/shell/spaceTravel";
import { usePlaceArt } from "../../shared/ui/art/usePlaceArt";
import { usePersonPresenceLookup } from "../../shared/presence/contactPresenceStore";
import { HubAvatar } from "../../shared/ui/primitive/HubAvatar";
import { HubBadge } from "../../shared/ui/primitive/HubBadge";
import { useUiLayoutStore } from "../../state/layout/uiLayoutStore";
import type { UiLayoutDocument } from "../../state/layout/schema";
import { orderHomeSpaces } from "./homeDockOrder";
import { useHomeSpaceReorder } from "./useHomeSpaceReorder";
import { homeSpacesPhase, HomeSpacesNotice } from "./HomeSpacesNotice";
import { useOwnedRetryFocus } from "../../shared/ui/focus/useOwnedRetryFocus";

/** Each Home nav list shows its first rows, then "Show all" (design-system 10.10). */
const MAX_HOME_LIST_ROWS = 8;

/** The contacts pinned to the switcher (design-system 9.5), by account id. */
function pinnedContactIds(document: UiLayoutDocument | null): ReadonlySet<string> {
  if (document === null) return new Set();
  return new Set(
    document.dock.pinned.flatMap((ref) => (ref.kind === "contact" ? [ref.accountId] : [])),
  );
}

/**
 * Home's nav column (design-system 9.6, 10.10): "Spaces" (every Space, place
 * thumbnail, name, unread when known; a row prepares its portal on intent and
 * travels with it) and "People" (accepted friends, pinned first; a row opens
 * the conversation with the peer portal). Each list shows its first 8 rows
 * with "Show all".
 */
export function HomeNav({
  accountId,
  contacts,
}: {
  accountId: string;
  contacts: readonly ContactSnapshot[];
}) {
  const { messages } = useI18n();
  return (
    <NavSlot label={messages.home.title}>
      <div data-scope="home-nav" data-part="root" className="hub-has-scope hub-scope-home-nav hub-has-part hub-part-root">
        <HomeSpacesSection accountId={accountId} />
        <HomePeopleSection accountId={accountId} contacts={contacts} />
      </div>
    </NavSlot>
  );
}

function HomeSpacesSection({ accountId }: { accountId: string }) {
  const { messages, localeTag } = useI18n();
  const text = messages.home;
  const entry = useScopedSpaceQuery(accountId, SCOPED_SPACE_LIST_KEY);
  const spaces = entry?.kind === "spaceList" ? entry.spaces : [];
  const syncing = entry?.kind === "spaceList" ? entry.syncing : [];
  const heldLayout = useUiLayoutStore((state) => state.accountId === accountId ? state.document : null);
  const ordered = useMemo(() => orderHomeSpaces(spaces, heldLayout?.dock ?? null, localeTag), [spaces, heldLayout, localeTag]);
  const listRef = useRef<HTMLUListElement>(null);
  const reorder = useHomeSpaceReorder(accountId, listRef, ordered.map((space) => space.spaceId));
  const visible = ordered.slice(0, MAX_HOME_LIST_ROWS);
  const phase = homeSpacesPhase(entry?.kind === "spaceList" ? entry : null,
    visible.length + syncing.length);
  const empty = phase === "empty";
  const retryFocus = useOwnedRetryFocus(() => document.getElementById("home-nav-spaces")
    ?.closest("section") ?? null, phase === "loading", accountId);
  return (
    <section
      data-scope="home-nav"
      data-part="section"
      data-section="spaces"
      aria-labelledby="home-nav-spaces" className="hub-has-scope hub-scope-home-nav hub-has-part hub-part-section"
    >
      <div data-scope="home-nav" data-part="section-header" className="hub-has-scope hub-scope-home-nav hub-has-part hub-part-section-header">
        <h2
          id="home-nav-spaces"
          tabIndex={-1}
          data-scope="home-nav"
          data-part="section-title"
          data-type="section-label" className="hub-has-scope hub-scope-home-nav hub-has-part hub-part-section-title"
        >
          {text.spacesSectionTitle}
        </h2>
      </div>
      {phase === "loading" || phase === "error" ? (
        <HomeSpacesNotice accountId={accountId} failed={phase === "error"}
          errorCode={entry?.errorCode ?? null} onRetryFocus={retryFocus} />
      ) : empty ? (
        <p data-scope="home-nav" data-part="note" data-type="caption" className="hub-has-scope hub-scope-home-nav hub-has-part hub-part-note">
          {text.noSpacesYet}
        </p>
      ) : (
        <ul ref={listRef} data-scope="home-nav" data-part="list" aria-labelledby="home-nav-spaces" className="hub-has-scope hub-scope-home-nav hub-has-part hub-part-list">
          {visible.map((space) => (
            <HomeSpaceRow key={space.spaceId} accountId={accountId} spaceId={space.spaceId} name={space.name} reorder={reorder.bindings(space.spaceId, space.name)} />
          ))}
          {syncing.map((item) => (
            <HomeSyncingSpaceRow key={item.spaceId} text={text} state={item.state} />
          ))}
        </ul>
      )}
      {reorder.menuNode}
      {!empty && phase !== "loading" && (
        <Link
          to={productRoutePaths.spaces}
          state={productLocationState(accountId)}
          data-scope="home-nav"
          data-part="show-all" className="hub-has-scope hub-scope-home-nav hub-has-part hub-part-show-all"
        >
          {text.showAllSpaces}
        </Link>
      )}
    </section>
  );
}

function HomeSpaceRow({
  accountId,
  spaceId,
  name,
  reorder,
}: {
  accountId: string;
  spaceId: string;
  name: string;
  reorder: ReturnType<ReturnType<typeof useHomeSpaceReorder>["bindings"]>;
}) {
  const { messages } = useI18n();
  const spaceTravel = useSpaceTravel();
  const prepare = usePortalPrepare(spaceId);
  const channelsEntry = useScopedSpaceQuery(accountId, scopedChannelsKey(spaceId));
  const unread = spaceUnread(channelsEntry?.kind === "channels" ? channelsEntry.channels : null);
  const place = placeOfSpace(spaceId);

  function onClick(event: MouseEvent<HTMLAnchorElement>) {
    if (event.button !== 0 || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) {
      return;
    }
    event.preventDefault();
    spaceTravel({
      spaceId,
      origin: event.currentTarget.getBoundingClientRect(),
      keyboard: event.detail === 0,
    });
  }

  return (
    <li data-scope="home-nav" data-part="item" data-row="space" data-home-space={spaceId} className="hub-has-scope hub-scope-home-nav hub-has-part hub-part-item">
      <Link
        to={`${productRoutePaths.spaces}/${encodeURIComponent(spaceId)}`}
        state={productLocationState(accountId)}
        {...anatomyProps("a", {
"data-scope": "nav-item",
"data-part": "root",
"data-row": "space",
"onClick": onClick,
...(prepare),
...(reorder)
})}
      >
        <span data-scope="nav-item" data-part="icon" aria-hidden="true" className="hub-has-scope hub-scope-nav-item hub-has-part hub-part-icon">
          <HomeSpaceThumb place={place} />
        </span>
        <span data-scope="nav-item" data-part="label" data-type="nav-item" className="hub-has-scope hub-scope-nav-item hub-has-part hub-part-label">
          <span data-scope="home-nav" data-part="name" lang={userTextLang(name)} className="hub-has-scope hub-scope-home-nav hub-has-part hub-part-name">
            {name}
          </span>
        </span>
        {unread !== null && unread > 0 && (
          <span data-scope="nav-item" data-part="end" className="hub-has-scope hub-scope-nav-item hub-has-part hub-part-end">
            <HubBadge kind="count" tone="accent" size="sm" value={unread} />
            <span className="hub-visually-hidden">{messages.home.spaceUnreadCount(unread)}</span>
          </span>
        )}
      </Link>
    </li>
  );
}

/** A Space's place, small: Home's nav rows (24) and its unread Spaces (32). */
export function HomeSpaceThumb({ place, size = 24 }: { place: PlaceRef; size?: 24 | 32 }) {
  const art = usePlaceArt({ place, kind: "thumb", size });
  return (
    <span data-scope="home-nav" data-part="space-thumb" data-size={size} className="hub-has-scope hub-scope-home-nav hub-has-part hub-part-space-thumb">
      {art.status === "url" && <img src={art.url} alt="" />}
    </span>
  );
}

function HomeSyncingSpaceRow({
  text,
  state,
}: {
  text: MessageCatalog["home"];
  state: "connecting" | "noPeerReachable";
}) {
  return (
    <li data-scope="home-nav" data-part="item" data-row="space" data-state="syncing" className="hub-has-scope hub-scope-home-nav hub-has-part hub-part-item">
      <span data-scope="nav-item" data-part="root" data-row="space" aria-disabled="true" className="hub-has-scope hub-scope-nav-item hub-has-part hub-part-root">
        <span data-scope="nav-item" data-part="icon" aria-hidden="true" className="hub-has-scope hub-scope-nav-item hub-has-part hub-part-icon">
          <span data-scope="home-nav" data-part="space-thumb" data-state="syncing" className="hub-has-scope hub-scope-home-nav hub-has-part hub-part-space-thumb" />
        </span>
        <span data-scope="nav-item" data-part="label" data-type="nav-item" className="hub-has-scope hub-scope-nav-item hub-has-part hub-part-label">
          <span data-scope="home-nav" data-part="name" className="hub-has-scope hub-scope-home-nav hub-has-part hub-part-name">
            {text.syncingSpaceName}
          </span>
          <span data-scope="home-nav" data-part="status" data-type="caption" className="hub-has-scope hub-scope-home-nav hub-has-part hub-part-status">
            {state === "connecting" ? text.syncingSpaceConnecting : text.syncingSpaceNoPeer}
          </span>
        </span>
      </span>
    </li>
  );
}

/** A friend's presence at the row's end: a dot named by its label; nothing while unknown. */
function HomePersonPresence({ shown }: { shown: { label: string; dot: "online" | "offline" | null } }) {
  if (shown.dot === null) return null;
  return (
    <span data-scope="home-nav" data-part="presence" data-presence={shown.dot} role="img"
      aria-label={shown.label} title={shown.label}
      className="hub-has-scope hub-scope-home-nav hub-has-part hub-part-presence"
    />
  );
}

function HomePeopleSection({
  accountId,
  contacts,
}: {
  accountId: string;
  contacts: readonly ContactSnapshot[];
}) {
  const { localeTag, messages } = useI18n();
  const text = messages.home;
  const document = useUiLayoutStore((state) => state.document);
  const peerTravel = usePeerTravel();
  const presenceOf = usePersonPresenceLookup(accountId);
  const entries = useMemo(() => {
    const collator = new Intl.Collator(localeTag, { sensitivity: "base" });
    const pinned = pinnedContactIds(document);
    return contacts
      .filter((contact) => contact.state === "accepted")
      .map((contact) => ({
        contact,
        name: contact.profile?.displayName ?? shortId(contact.accountId),
        pinned: pinned.has(contact.accountId),
      }))
      .sort((left, right) => {
        if (left.pinned !== right.pinned) return left.pinned ? -1 : 1;
        return collator.compare(left.name, right.name);
      });
  }, [contacts, document, localeTag]);
  const visible = entries.slice(0, MAX_HOME_LIST_ROWS);

  function openPerson(event: MouseEvent<HTMLAnchorElement>, peerAccountId: string) {
    if (event.button !== 0 || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) {
      return;
    }
    event.preventDefault();
    peerTravel({
      peerAccountId,
      origin: event.currentTarget.getBoundingClientRect(),
      keyboard: event.detail === 0,
    });
  }

  return (
    <section
      data-scope="home-nav"
      data-part="section"
      data-section="people"
      aria-labelledby="home-nav-people" className="hub-has-scope hub-scope-home-nav hub-has-part hub-part-section"
    >
      <div data-scope="home-nav" data-part="section-header" className="hub-has-scope hub-scope-home-nav hub-has-part hub-part-section-header">
        <h2
          id="home-nav-people"
          data-scope="home-nav"
          data-part="section-title"
          data-type="section-label" className="hub-has-scope hub-scope-home-nav hub-has-part hub-part-section-title"
        >
          {text.peopleSectionTitle}
        </h2>
      </div>
      {visible.length === 0 ? (
        <p data-scope="home-nav" data-part="note" data-type="caption" className="hub-has-scope hub-scope-home-nav hub-has-part hub-part-note">
          {text.noPeopleYet}
        </p>
      ) : (
        <ul data-scope="home-nav" data-part="list" aria-labelledby="home-nav-people" className="hub-has-scope hub-scope-home-nav hub-has-part hub-part-list">
          {visible.map((entry) => (
            <li key={entry.contact.accountId} data-scope="home-nav" data-part="item" data-row="person" className="hub-has-scope hub-scope-home-nav hub-has-part hub-part-item">
              <Link
                to={`${productRoutePaths.messages}/classic/${encodeURIComponent(entry.contact.accountId)}`}
                state={productLocationState(accountId)}
                data-scope="nav-item"
                data-part="root"
                data-row="person"
                data-pinned={entry.pinned ? "" : undefined}
                onClick={(event) => openPerson(event, entry.contact.accountId)} className="hub-has-scope hub-scope-nav-item hub-has-part hub-part-root"
              >
                <span data-scope="nav-item" data-part="icon" aria-hidden="true" className="hub-has-scope hub-scope-nav-item hub-has-part hub-part-icon">
                  <HubAvatar seed={entry.contact.accountId} name={entry.name} size="lg" standalone={false} />
                </span>
                <span data-scope="nav-item" data-part="label" data-type="nav-item" className="hub-has-scope hub-scope-nav-item hub-has-part hub-part-label">
                  <span data-scope="home-nav" data-part="name" lang={userTextLang(entry.name)} className="hub-has-scope hub-scope-home-nav hub-has-part hub-part-name">
                    {entry.name}
                  </span>
                </span>
                <HomePersonPresence shown={presenceOf(entry.contact.accountId)} />
              </Link>
            </li>
          ))}
        </ul>
      )}
      {visible.length > 0 && (
        <Link
          to={productRoutePaths.people}
          state={productLocationState(accountId)}
          data-scope="home-nav"
          data-part="show-all" className="hub-has-scope hub-scope-home-nav hub-has-part hub-part-show-all"
        >
          {text.showAllPeople}
        </Link>
      )}
    </section>
  );
}
