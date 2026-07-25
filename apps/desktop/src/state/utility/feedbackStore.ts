import { useStore } from "zustand";
import { createStore, type StoreApi } from "zustand/vanilla";

import {
  feedbackOwnerKey,
  type FeedbackNotice,
  type FeedbackOwner,
} from "../../features/feedback/feedbackModel";

export interface FeedbackState {
  notices: Record<string, FeedbackNotice>;
  order: string[];
  expiresAt: Record<string, number>;
  announcement: {
    owner: FeedbackOwner;
    text: string;
  } | null;
  publish(notice: FeedbackNotice, announcement: string): void;
  dismiss(owner: FeedbackOwner): void;
  pruneExpired(now?: number): void;
  reset(): void;
}

export type FeedbackStore = StoreApi<FeedbackState>;
export const MAX_FEEDBACK_NOTICES = 5;
export const FEEDBACK_NOTICE_TTL_MS = 20_000;

export function createFeedbackStore(): FeedbackStore {
  return createStore<FeedbackState>()((set) => ({
    notices: {},
    order: [],
    expiresAt: {},
    announcement: null,
    publish: (notice, announcement) =>
      set((state) => {
        const key = feedbackOwnerKey(notice.owner);
        const notices = {
          ...state.notices,
          [key]: notice,
        };
        const order = [...state.order.filter((candidate) => candidate !== key), key];
        const expiresAt = {
          ...state.expiresAt,
          [key]: Date.now() + FEEDBACK_NOTICE_TTL_MS,
        };
        while (order.length > MAX_FEEDBACK_NOTICES) {
          const evicted = order.shift();
          if (evicted !== undefined) {
            delete notices[evicted];
            delete expiresAt[evicted];
          }
        }
        return {
          notices,
          order,
          expiresAt,
          announcement: { owner: notice.owner, text: announcement },
        };
      }),
    dismiss: (owner) =>
      set((state) => {
        const key = feedbackOwnerKey(owner);
        const notices = { ...state.notices };
        const expiresAt = { ...state.expiresAt };
        delete notices[key];
        delete expiresAt[key];
        return {
          notices,
          expiresAt,
          order: state.order.filter((candidate) => candidate !== key),
          announcement:
            state.announcement !== null &&
            feedbackOwnerKey(state.announcement.owner) ===
              feedbackOwnerKey(owner)
              ? null
              : state.announcement,
        };
      }),
    pruneExpired: (now = Date.now()) =>
      set((state) => {
        const expired = new Set(
          state.order.filter((key) => (state.expiresAt[key] ?? 0) <= now),
        );
        if (expired.size === 0) return state;
        return {
          notices: Object.fromEntries(
            Object.entries(state.notices).filter(([key]) => !expired.has(key)),
          ),
          order: state.order.filter((key) => !expired.has(key)),
          expiresAt: Object.fromEntries(
            Object.entries(state.expiresAt).filter(([key]) => !expired.has(key)),
          ),
          announcement: state.announcement,
        };
      }),
    reset: () =>
      set({ notices: {}, order: [], expiresAt: {}, announcement: null }),
  }));
}

export const feedbackStore = createFeedbackStore();

export function useFeedbackStore<Selected>(
  selector: (state: FeedbackState) => Selected,
): Selected {
  return useStore(feedbackStore, selector);
}
