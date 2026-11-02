import {
  commandErrorCode,
  getActivityPage,
  getRecentActivity,
  type ActivityCursorSnapshot,
  type ActivityItemSnapshot,
  type ActivityPageResponse,
  type ContentProviderActivitySnapshot,
  type RecentActivityResponse,
} from "../../bridge/backend";
import {
  activityStore,
  type ActivityStore,
} from "./activityStore";

const MAX_RECENT_ITEMS = 50;

interface ActivityQueries {
  recent(): Promise<RecentActivityResponse>;
  page(
    after: ActivityCursorSnapshot | null,
  ): Promise<ActivityPageResponse>;
}

export function createActivityQueryAdapter({
  store = activityStore,
  queries = {
    recent: getRecentActivity,
    page: getActivityPage,
  },
}: {
  store?: ActivityStore;
  queries?: ActivityQueries;
} = {}) {
  let recentVisible = false;
  let pageVisible = false;
  let recentStaleRevision: number | null = null;
  let pageStaleRevision: number | null = null;

  async function loadRecent(revision: number, force: boolean) {
    if (!recentVisible) return false;
    const current = store.getState().recent;
    if (
      !force &&
      current.requestedRevision !== null &&
      revision <= current.requestedRevision
    ) {
      return false;
    }
    const generation = current.requestGeneration + 1;
    store.setState({
      recent: {
        ...current,
        status: current.items === null ? "loading" : "refreshing",
        requestedRevision: revision,
        errorCode: null,
        requestGeneration: generation,
      },
    });
    try {
      const response = await queries.recent();
      const latest = store.getState().recent;
      if (!recentVisible || latest.requestGeneration !== generation) {
        return false;
      }
      store.setState({
        recent: {
          ...latest,
          status: "ready",
          items: response.items
            .slice(0, MAX_RECENT_ITEMS)
            .map(projectActivityItem),
          providerItems: response.providerItems
            .slice(0, MAX_RECENT_ITEMS)
            .map(projectProviderActivityItem),
          responseRevision: response.revision,
          errorCode: null,
        },
      });
      if (
        recentStaleRevision !== null &&
        recentStaleRevision <= revision
      ) {
        recentStaleRevision = null;
      }
      return true;
    } catch (error) {
      const latest = store.getState().recent;
      if (!recentVisible || latest.requestGeneration !== generation) {
        return false;
      }
      store.setState({
        recent: {
          ...latest,
          status: latest.items === null ? "error" : "degraded",
          errorCode: commandErrorCode(error),
        },
      });
      return false;
    }
  }

  async function loadPage(
    cursor: ActivityCursorSnapshot | null,
    revision: number,
    force: boolean,
  ) {
    if (!pageVisible) return false;
    const current = store.getState().page;
    const sameCursor = cursorEquals(current.cursor, cursor);
    if (
      sameCursor &&
      !force &&
      current.requestedRevision !== null &&
      revision <= current.requestedRevision
    ) {
      return false;
    }
    const generation = current.requestGeneration + 1;
    store.setState({
      page: {
        ...current,
        status: sameCursor && current.items !== null ? "refreshing" : "loading",
        cursor,
        items: sameCursor ? current.items : null,
        nextCursor: sameCursor ? current.nextCursor : null,
        requestedRevision: revision,
        errorCode: null,
        requestGeneration: generation,
      },
    });
    try {
      const response = await queries.page(cursor);
      const latest = store.getState().page;
      if (!pageVisible || latest.requestGeneration !== generation) {
        return false;
      }
      store.setState({
        page: {
          ...latest,
          status: "ready",
          items: response.items.map(projectActivityItem),
          nextCursor:
            response.nextCursor === null
              ? null
              : {
                  createdAtMs: response.nextCursor.createdAtMs,
                  deliveryId: response.nextCursor.deliveryId,
                },
          responseRevision: response.revision,
          errorCode: null,
        },
      });
      if (pageStaleRevision !== null && pageStaleRevision <= revision) {
        pageStaleRevision = null;
      }
      return true;
    } catch (error) {
      const latest = store.getState().page;
      if (!pageVisible || latest.requestGeneration !== generation) {
        return false;
      }
      store.setState({
        page: {
          ...latest,
          status: latest.items === null ? "error" : "degraded",
          errorCode: commandErrorCode(error),
        },
      });
      return false;
    }
  }

  return {
    openRecent(revision: number) {
      recentVisible = true;
      const requiredRevision = Math.max(
        revision,
        recentStaleRevision ?? revision,
      );
      return loadRecent(
        requiredRevision,
        store.getState().recent.items === null ||
          recentStaleRevision !== null,
      );
    },
    invalidateRecent(revision: number) {
      recentStaleRevision = Math.max(
        recentStaleRevision ?? -1,
        revision,
      );
      return loadRecent(revision, false);
    },
    retryRecent(revision: number) {
      return loadRecent(revision, true);
    },
    closeRecent() {
      recentVisible = false;
      const current = store.getState().recent;
      store.setState({
        recent: {
          ...current,
          requestGeneration: current.requestGeneration + 1,
        },
      });
    },
    openPage(cursor: ActivityCursorSnapshot | null, revision: number) {
      pageVisible = true;
      const requiredRevision = Math.max(
        revision,
        pageStaleRevision ?? revision,
      );
      return loadPage(
        cursor,
        requiredRevision,
        store.getState().page.items === null ||
          pageStaleRevision !== null,
      );
    },
    invalidatePage(cursor: ActivityCursorSnapshot | null, revision: number) {
      pageStaleRevision = Math.max(pageStaleRevision ?? -1, revision);
      return loadPage(cursor, revision, false);
    },
    retryPage() {
      const current = store.getState().page;
      return loadPage(
        current.cursor,
        current.requestedRevision ?? current.responseRevision ?? 0,
        true,
      );
    },
    closePage() {
      pageVisible = false;
      const current = store.getState().page;
      store.setState({
        page: {
          ...current,
          requestGeneration: current.requestGeneration + 1,
        },
      });
    },
  };
}

function projectActivityItem(item: ActivityItemSnapshot): ActivityItemSnapshot {
  return {
    deliveryId: item.deliveryId,
    packetId: item.packetId,
    localDeviceId: item.localDeviceId,
    localDeviceGeneration: item.localDeviceGeneration,
    direction: item.direction,
    peerAccountId: item.peerAccountId,
    deliveryRevision: item.deliveryRevision,
    packetKind: item.packetKind,
    contentType: item.contentType,
    byteCount: item.byteCount,
    createdAtMs: item.createdAtMs,
    state: item.state,
    issue: {
      reason: item.issue.reason,
      source: item.issue.source,
      retryAvailable: item.issue.retryAvailable,
      cancelAvailable: item.issue.cancelAvailable,
      needsUserAction: item.issue.needsUserAction,
      recovery: item.issue.recovery,
    },
    localDelivery:
      item.localDelivery === null
        ? null
        : {
            attemptCount: item.localDelivery.attemptCount,
            lastAttemptAtMs: item.localDelivery.lastAttemptAtMs,
            nextRetryAtMs: item.localDelivery.nextRetryAtMs,
            terminalAtMs: item.localDelivery.terminalAtMs,
            mailboxStored: item.localDelivery.mailboxStored,
            progress: item.localDelivery.progress,
          },
  };
}

function projectProviderActivityItem(
  item: ContentProviderActivitySnapshot,
): ContentProviderActivitySnapshot {
  return {
    sequence: item.sequence,
    occurredAtMs: item.occurredAtMs,
    direction: item.direction,
    outcome: item.outcome,
    byteCount: item.byteCount,
    contentIdPrefix: item.contentIdPrefix,
    ciphertextHashPrefix: item.ciphertextHashPrefix,
    endpointIdPrefix: item.endpointIdPrefix,
    authorizedPeerAccountId: item.authorizedPeerAccountId,
  };
}

function cursorEquals(
  left: ActivityCursorSnapshot | null,
  right: ActivityCursorSnapshot | null,
): boolean {
  return (
    left === right ||
    (left !== null &&
      right !== null &&
      left.createdAtMs === right.createdAtMs &&
      left.deliveryId === right.deliveryId)
  );
}

export const activityQueryAdapter = createActivityQueryAdapter();
