import { ArrowLeft, Link2, Plus, RotateCcw } from "lucide-react";
import { useNavigate } from "react-router";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import "../../mobile/MobileSpacesDashboard.css";

import { productLocationState, productRoutePaths } from "../../app/router/routeDescriptors";
import { useI18n } from "../../i18n/I18nProvider";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubCallout } from "../../shared/ui/primitive/HubCallout";
import { HubEmptyState } from "../../shared/ui/primitive/HubEmptyState";
import { HubSkeleton, HubSkeletonGroup } from "../../shared/ui/primitive/HubSkeleton";

import type { ScopedDepartureReason } from "./scopedSpaceDeparture";
import { fetchScopedSpaceChannels, fetchScopedSpaceList } from "./scopedSpaceQueries";
import { scopedSpaceQueryStore } from "./scopedSpaceQueryStore";
import { ScopedPendingJoinsList } from "./ScopedPendingJoinsList";
import { EmptyMobileSpacesHeader } from "./MobileSpacesHeader";

const SKELETON_CARDS = 4;

/** The Spaces route's edge screens in the stage (design-system 10.8). */
export type ScopedSpacesEdge =
  | { kind: "spaces-loading" }
  | { kind: "spaces-error"; errorCode: string | null }
  | { kind: "no-spaces"; onCreate(): void; onJoin(): void }
  | { kind: "invalid" }
  /** `reason` words the notice; `onDismiss`: "Back to Spaces" drops the notice for the Space list. */
  | { kind: "departed"; name: string; reason: ScopedDepartureReason; onDismiss(): void };

/**
 * `/spaces` without a Space (design-system 10.8): the first load's card
 * skeletons, the list's error with Retry, No Spaces (Create Space and Join
 * with a link), an invalid link, and the departure notice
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
        <section data-scope="space-edge" data-part="root" data-kind="loading"
          className="hub-has-scope hub-scope-space-edge hub-has-part hub-part-root"
        >
          <HubSkeletonGroup label={text.railLoading}>
            <span data-scope="space-edge" data-part="cards"
              className="hub-has-scope hub-scope-space-edge hub-has-part hub-part-cards"
            >
              {Array.from({ length: SKELETON_CARDS }, (_, index) => (
                <span key={index} data-scope="space-edge" data-part="card-skeleton"
                  className="hub-has-scope hub-scope-space-edge hub-has-part hub-part-card-skeleton"
                >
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
        <section data-scope="space-edge" data-part="root" data-kind="error"
          className="hub-has-scope hub-scope-space-edge hub-has-part hub-part-root"
        >
          <HubEmptyState
            kind="error"
            size="page"
            title={text.railErrorTitle}
            description={text.errorMessage(edge.errorCode)}
            actions={
              <>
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
        <section data-scope="space-edge" data-part="root" data-kind="no-spaces"
          className="hub-has-scope hub-scope-space-edge hub-has-part hub-part-root"
        >
          {isMobileRuntime() && <EmptyMobileSpacesHeader onCreate={edge.onCreate} onJoin={edge.onJoin} />}
          <ScopedPendingJoinsList />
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
                  {text.joinWithLinkTitle}
                </HubButton>
              </>
            }
          />
        </section>
      );
    case "invalid":
      return (
        <section data-scope="space-edge" data-part="root" data-kind="invalid"
          className="hub-has-scope hub-scope-space-edge hub-has-part hub-part-root"
        >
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
        <section data-scope="space-edge" data-part="root" data-kind="departed" data-reason={edge.reason}
          className="hub-has-scope hub-scope-space-edge hub-has-part hub-part-root"
        >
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

/** A Space scene's edge screens in the stage (design-system 10.8). */
export type ScopedSceneEdge =
  | "no-channels"
  | "pick-channel"
  | "channel-missing"
  | "channels-error"
  /** Plan slice S1: an app room, which this build does not render. */
  | "channel-update";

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
        <section data-scope="space-edge" data-part="root" data-kind="no-channels"
          className="hub-has-scope hub-scope-space-edge hub-has-part hub-part-root"
        >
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
        <section data-scope="space-edge" data-part="root" data-kind="pick-channel"
          className="hub-has-scope hub-scope-space-edge hub-has-part hub-part-root"
        >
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
        <section data-scope="space-edge" data-part="root" data-kind="channel-missing"
          className="hub-has-scope hub-scope-space-edge hub-has-part hub-part-root"
        >
          <HubEmptyState
            kind="not-found"
            size="page"
            title={text.channelMissingTitle}
            description={text.channelMissingDescription}
          />
        </section>
      );
    case "channel-update":
      return (
        <section data-scope="space-edge" data-part="root" data-kind="channel-update"
          className="hub-has-scope hub-scope-space-edge hub-has-part hub-part-root"
        >
          <HubEmptyState
            kind="not-found"
            size="page"
            title={text.channelAppUpdateTitle}
            description={text.channelAppUpdateDescription}
          />
        </section>
      );
    case "channels-error":
      return (
        <section data-scope="space-edge" data-part="root" data-kind="error"
          className="hub-has-scope hub-scope-space-edge hub-has-part hub-part-root"
        >
          <HubEmptyState
            kind="error"
            size="page"
            title={text.sidebarErrorTitle}
            description={text.errorMessage(errorCode)}
            actions={
              <>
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
