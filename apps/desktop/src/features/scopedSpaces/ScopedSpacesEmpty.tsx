import { ArrowLeft, Link2, Plus, RotateCcw } from "lucide-react";
import type { MouseEvent } from "react";
import { useNavigate } from "react-router";

import { usePortalPrepare } from "../../app/shell/usePortalPrepare";
import { useSpaceTravel } from "../../app/shell/spaceTravel";
import { productLocationState, productRoutePaths } from "../../app/router/routeDescriptors";
import type { ScopedSpaceSummary } from "../../bridge/scopedSpacesBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { userTextLang } from "../../shared/theme/userTextLang";
import { usePlaceArt } from "../../shared/ui/art/usePlaceArt";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubCallout } from "../../shared/ui/primitive/HubCallout";
import { HubEmptyState } from "../../shared/ui/primitive/HubEmptyState";
import { HubSkeleton, HubSkeletonGroup } from "../../shared/ui/primitive/HubSkeleton";
import { useSpaceArt } from "../../state/appearance/spaceArtStore";
import { safeDiagnosticCode } from "../feedback/feedbackModel";

import type { ScopedDepartureReason } from "./scopedSpaceDeparture";
import { fetchScopedSpaceChannels, fetchScopedSpaceList } from "./scopedSpaceQueries";
import { scopedSpaceQueryStore } from "./scopedSpaceQueryStore";

const CARD_THUMB_PX = 96;
const SKELETON_CARDS = 4;

/** The Spaces route's edge screens in the stage (design-system 10.8). */
export type ScopedSpacesEdge =
  | { kind: "spaces-loading" }
  | { kind: "spaces-error"; errorCode: string | null }
  | { kind: "no-spaces"; onCreate(): void; onJoin(): void }
  | { kind: "pick-space"; spaces: readonly ScopedSpaceSummary[]; codes: ReadonlyMap<string, string> }
  | { kind: "invalid" }
  /** `reason` words the notice; `onDismiss`: "Back to Spaces" drops the notice for the Space list. */
  | { kind: "departed"; name: string; reason: ScopedDepartureReason; onDismiss(): void };

/**
 * `/spaces` without a Space (design-system 10.8): the first load's card
 * skeletons, the list's error with Retry, No Spaces (Create Space and Join
 * with a link), Select a Space (its cards prepare their portals on pointer
 * intent and focus, and travel), an invalid link, and the departure notice
 * after this account left, was removed, or the Space was deleted.
 */
export function ScopedSpacesEmpty({ edge, accountId }: { edge: ScopedSpacesEdge; accountId: string }) {
  const { messages } = useI18n();
  const text = messages.scopedSpaces;
  const manage = messages.spaceManage;
  const navigate = useNavigate();
  const backToSpaces = (
    <HubButton
      variant="secondary"
      icon={<ArrowLeft aria-hidden="true" size={16} />}
      data-route-focus-fallback=""
      onClick={() => void navigate(productRoutePaths.spaces, { replace: true, state: productLocationState(accountId) })}
    >
      {text.backToSpaces}
    </HubButton>
  );

  switch (edge.kind) {
    case "spaces-loading":
      return (
        <section data-scope="space-edge" data-part="root" data-kind="loading">
          <HubSkeletonGroup label={text.railLoading}>
            <span data-scope="space-edge" data-part="cards">
              {Array.from({ length: SKELETON_CARDS }, (_, index) => (
                <span key={index} data-scope="space-edge" data-part="card-skeleton">
                  <HubSkeleton shape="circle" />
                  <HubSkeleton width="medium" />
                </span>
              ))}
            </span>
          </HubSkeletonGroup>
        </section>
      );
    case "spaces-error":
      return (
        <section data-scope="space-edge" data-part="root" data-kind="error">
          <HubEmptyState
            kind="error"
            size="page"
            title={text.railErrorTitle}
            description={text.errorMessage(edge.errorCode)}
            actions={
              <>
                <ScopedErrorCode code={edge.errorCode} />
                <HubButton
                  variant="secondary"
                  icon={<RotateCcw aria-hidden="true" size={16} />}
                  onClick={() => void fetchScopedSpaceList(scopedSpaceQueryStore)}
                >
                  {text.retry}
                </HubButton>
              </>
            }
          />
        </section>
      );
    case "no-spaces":
      return (
        <section data-scope="space-edge" data-part="root" data-kind="no-spaces">
          <HubEmptyState
            kind="no-spaces"
            size="page"
            title={text.railEmptyTitle}
            description={text.railEmptyDescription}
            actions={
              <>
                <HubButton variant="primary" icon={<Plus aria-hidden="true" size={16} />} onClick={edge.onCreate}>
                  {text.createSpace}
                </HubButton>
                <HubButton variant="secondary" icon={<Link2 aria-hidden="true" size={16} />} onClick={edge.onJoin}>
                  {text.joinWithLink}
                </HubButton>
              </>
            }
          />
        </section>
      );
    case "pick-space":
      return (
        <section data-scope="space-edge" data-part="root" data-kind="pick-space" aria-label={text.pickSpaceTitle}>
          <HubEmptyState
            kind="pick-space"
            size="panel"
            title={text.pickSpaceTitle}
            description={text.selectSpacePrompt}
          />
          <ul data-scope="space-edge" data-part="cards" aria-label={text.railTitle}>
            {edge.spaces.map((space) => (
              <SpaceCard key={space.spaceId} space={space} code={edge.codes.get(space.spaceId) ?? ""} />
            ))}
          </ul>
        </section>
      );
    case "invalid":
      return (
        <section data-scope="space-edge" data-part="root" data-kind="invalid">
          <HubEmptyState
            kind="not-found"
            size="page"
            title={text.invalidLinkTitle}
            description={text.invalidLinkDescription}
            actions={backToSpaces}
          />
        </section>
      );
    case "departed": {
      const deleted = edge.reason !== "left";
      return (
        <section data-scope="space-edge" data-part="root" data-kind="departed" data-reason={edge.reason}>
          <HubCallout
            tone="info"
            title={deleted ? manage.spaceDeletedTitle : text.spaceDepartedTitle}
            role="status"
            actions={
              <HubButton variant="secondary" icon={<ArrowLeft aria-hidden="true" size={16} />} onClick={edge.onDismiss}>
                {text.backToSpaces}
              </HubButton>
            }
          >
            {edge.reason === "left"
              ? text.spaceDepartedNotice(edge.name)
              : edge.reason === "deleted"
                ? manage.spaceDeletedNotice(edge.name)
                : manage.spaceDeletedByOwnerNotice(edge.name)}
          </HubCallout>
        </section>
      );
    }
  }
}

/** One Space in "Select a Space": its place, code and name; prepares its portal on intent. */
function SpaceCard({ space, code }: { space: ScopedSpaceSummary; code: string }) {
  const travel = useSpaceTravel();
  const prepare = usePortalPrepare(space.spaceId);
  const place = useSpaceArt(space.spaceId);
  const art = usePlaceArt({ place, kind: "thumb", size: CARD_THUMB_PX });
  const lang = userTextLang(space.name);
  return (
    <li data-scope="space-card" data-part="root">
      <button
        type="button"
        data-scope="space-card"
        data-part="button"
        {...prepare}
        onClick={(event: MouseEvent<HTMLButtonElement>) =>
          travel({
            spaceId: space.spaceId,
            origin: event.currentTarget.getBoundingClientRect(),
            keyboard: event.detail === 0,
          })
        }
      >
        <span data-scope="space-card" data-part="thumb" aria-hidden="true">
          {art.status === "url" ? <img src={art.url} alt="" draggable={false} /> : null}
          <span data-scope="space-card" data-part="code" data-type="badge">
            {code}
          </span>
        </span>
        <span data-scope="space-card" data-part="name" data-type="panel-title" data-truncate="" lang={lang}>
          {space.name}
        </span>
      </button>
    </li>
  );
}

/** A Space scene's edge screens in the stage (design-system 10.8). */
export type ScopedSceneEdge = "no-channels" | "pick-channel" | "channel-missing" | "channels-error";

export function ScopedSceneEmpty({
  kind,
  spaceId,
  errorCode,
  onCreateChannel,
}: {
  kind: ScopedSceneEdge;
  spaceId: string;
  errorCode: string | null;
  /** Set for the owner: Create channel. */
  onCreateChannel: (() => void) | null;
}) {
  const { messages } = useI18n();
  const text = messages.scopedSpaces;
  const create =
    onCreateChannel === null ? undefined : (
      <HubButton variant="primary" icon={<Plus aria-hidden="true" size={16} />} onClick={onCreateChannel}>
        {text.createChannel}
      </HubButton>
    );
  switch (kind) {
    case "no-channels":
      return (
        <section data-scope="space-edge" data-part="root" data-kind="no-channels">
          <HubEmptyState
            kind="no-channels"
            size="page"
            title={text.noChannelsTitle}
            description={text.sidebarEmpty}
            actions={create}
          />
        </section>
      );
    case "pick-channel":
      return (
        <section data-scope="space-edge" data-part="root" data-kind="pick-channel">
          <HubEmptyState
            kind="pick-space"
            size="page"
            title={text.pickChannelTitle}
            description={text.selectChannelPrompt}
            actions={create}
          />
        </section>
      );
    case "channel-missing":
      return (
        <section data-scope="space-edge" data-part="root" data-kind="channel-missing">
          <HubEmptyState
            kind="not-found"
            size="page"
            title={text.channelMissingTitle}
            description={text.channelMissingDescription}
          />
        </section>
      );
    case "channels-error":
      return (
        <section data-scope="space-edge" data-part="root" data-kind="error">
          <HubEmptyState
            kind="error"
            size="page"
            title={text.sidebarErrorTitle}
            description={text.errorMessage(errorCode)}
            actions={
              <>
                <ScopedErrorCode code={errorCode} />
                <HubButton
                  variant="secondary"
                  icon={<RotateCcw aria-hidden="true" size={16} />}
                  onClick={() => void fetchScopedSpaceChannels(scopedSpaceQueryStore, spaceId)}
                >
                  {text.retry}
                </HubButton>
              </>
            }
          />
        </section>
      );
  }
}

/** An error state's diagnostic code (design-system 10.1): selectable, a known-safe code or "backend_unavailable". */
export function ScopedErrorCode({ code }: { code: string | null }) {
  return (
    <code data-scope="space-error" data-part="code" data-type="micro" data-selectable="">
      {safeDiagnosticCode(code)}
    </code>
  );
}
