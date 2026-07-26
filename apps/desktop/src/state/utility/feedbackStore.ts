import { useStore } from "zustand";
import { createStore, type StoreApi } from "zustand/vanilla";

import {
  feedbackSemanticKey,
  type FeedbackNotice,
  type FeedbackOwner,
  type FeedbackSemanticKey,
} from "../../features/feedback/feedbackModel";

export interface LiveAnnouncement {
  id: number;
  owner: FeedbackOwner;
  noticeKey: FeedbackSemanticKey;
  text: string;
  expiresAt: number;
}

export interface FeedbackState {
  notices: Record<FeedbackSemanticKey, FeedbackNotice>;
  order: FeedbackSemanticKey[];
  expiresAt: Record<FeedbackSemanticKey, number>;
  announcement: LiveAnnouncement | null;
  nextAnnouncementId: number;
  publish(notice: FeedbackNotice, announcement: string): void;
  dismiss(notice: FeedbackNotice): void;
  resolve(notice: FeedbackNotice): void;
  resolveIfGeneration(
    key: FeedbackSemanticKey,
    generation: number,
  ): boolean;
  clearAnnouncement(id: number): void;
  pruneExpired(now?: number): void;
  reset(): void;
}

export type FeedbackStore = StoreApi<FeedbackState>;
export const MAX_TRANSIENT_FEEDBACK_NOTICES = 3;
export const TRANSIENT_FEEDBACK_NOTICE_TTL_MS = 20_000;
export const FEEDBACK_ANNOUNCEMENT_TTL_MS = 5_000;

function removeNotice(
  state: FeedbackState,
  key: FeedbackSemanticKey,
): Pick<FeedbackState, "notices" | "order" | "expiresAt" | "announcement"> {
  const notices = { ...state.notices };
  const expiresAt = { ...state.expiresAt };
  delete notices[key];
  delete expiresAt[key];
  return {
    notices,
    expiresAt,
    order: state.order.filter((candidate) => candidate !== key),
    announcement:
      state.announcement?.noticeKey === key ? null : state.announcement,
  };
}

export function createFeedbackStore(): FeedbackStore {
  return createStore<FeedbackState>()((set) => ({
    notices: {},
    order: [],
    expiresAt: {},
    announcement: null,
    nextAnnouncementId: 0,
    publish: (notice, announcement) =>
      set((state) => {
        const now = Date.now();
        const key = feedbackSemanticKey(notice);
        const existing = state.notices[key];
        if (
          existing !== undefined &&
          notice.owner.generation < existing.owner.generation
        ) {
          return state;
        }
        const effectiveNotice =
          existing?.policy.durability === "persistent" &&
          notice.policy.durability === "transient"
            ? { ...notice, policy: existing.policy }
            : notice;
        const notices = {
          ...state.notices,
          [key]: effectiveNotice,
        };
        const order = [
          ...state.order.filter((candidate) => candidate !== key),
          key,
        ];
        const expiresAt = { ...state.expiresAt };
        if (effectiveNotice.policy.durability === "transient") {
          expiresAt[key] = now + TRANSIENT_FEEDBACK_NOTICE_TTL_MS;
        } else {
          delete expiresAt[key];
        }

        const transientKeys = () =>
          order.filter(
            (candidate) =>
              notices[candidate]?.policy.durability === "transient",
          );
        while (
          transientKeys().length > MAX_TRANSIENT_FEEDBACK_NOTICES
        ) {
          const evicted = transientKeys()[0];
          order.splice(order.indexOf(evicted), 1);
          delete notices[evicted];
          delete expiresAt[evicted];
        }

        const announcementId = state.nextAnnouncementId + 1;
        return {
          notices,
          order,
          expiresAt,
          announcement: {
            id: announcementId,
            owner: effectiveNotice.owner,
            noticeKey: key,
            text: announcement,
            expiresAt: now + FEEDBACK_ANNOUNCEMENT_TTL_MS,
          },
          nextAnnouncementId: announcementId,
        };
      }),
    dismiss: (notice) =>
      set((state) => removeNotice(state, feedbackSemanticKey(notice))),
    resolve: (notice) =>
      set((state) => {
        const key = feedbackSemanticKey(notice);
        return state.notices[key]?.policy.dismissal ===
          "explicit-or-canonical-resolution"
          ? removeNotice(state, key)
          : state;
      }),
    resolveIfGeneration: (key, generation) => {
      let resolved = false;
      set((state) => {
        const current = state.notices[key];
        if (
          current === undefined ||
          current.owner.generation !== generation ||
          current.policy.dismissal !==
            "explicit-or-canonical-resolution"
        ) {
          return state;
        }
        resolved = true;
        return removeNotice(state, key);
      });
      return resolved;
    },
    clearAnnouncement: (id) =>
      set((state) =>
        state.announcement?.id === id ? { announcement: null } : state,
      ),
    pruneExpired: (now = Date.now()) =>
      set((state) => {
        const expired = new Set(
          state.order.filter((key) => {
            const notice = state.notices[key];
            return (
              notice?.policy.durability === "transient" &&
              (state.expiresAt[key] ?? 0) <= now
            );
          }),
        );
        const announcement =
          state.announcement !== null &&
          state.announcement.expiresAt <= now
            ? null
            : state.announcement;
        if (
          expired.size === 0 &&
          announcement === state.announcement
        ) {
          return state;
        }
        return {
          notices: Object.fromEntries(
            Object.entries(state.notices).filter(
              ([key]) => !expired.has(key),
            ),
          ),
          order: state.order.filter((key) => !expired.has(key)),
          expiresAt: Object.fromEntries(
            Object.entries(state.expiresAt).filter(
              ([key]) => !expired.has(key),
            ),
          ),
          announcement,
        };
      }),
    reset: () =>
      set({
        notices: {},
        order: [],
        expiresAt: {},
        announcement: null,
      }),
  }));
}

export const feedbackStore = createFeedbackStore();

export function useFeedbackStore<Selected>(
  selector: (state: FeedbackState) => Selected,
): Selected {
  return useStore(feedbackStore, selector);
}
