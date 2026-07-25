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
  announcement: {
    owner: FeedbackOwner;
    text: string;
  } | null;
  publish(notice: FeedbackNotice, announcement: string): void;
  dismiss(owner: FeedbackOwner): void;
  reset(): void;
}

export type FeedbackStore = StoreApi<FeedbackState>;
export const MAX_FEEDBACK_NOTICES = 5;

export function createFeedbackStore(): FeedbackStore {
  return createStore<FeedbackState>()((set) => ({
    notices: {},
    order: [],
    announcement: null,
    publish: (notice, announcement) =>
      set((state) => {
        const key = feedbackOwnerKey(notice.owner);
        const notices = {
          ...state.notices,
          [key]: notice,
        };
        const order = [...state.order.filter((candidate) => candidate !== key), key];
        while (order.length > MAX_FEEDBACK_NOTICES) {
          const evicted = order.shift();
          if (evicted !== undefined) delete notices[evicted];
        }
        return {
          notices,
          order,
          announcement: { owner: notice.owner, text: announcement },
        };
      }),
    dismiss: (owner) =>
      set((state) => {
        const key = feedbackOwnerKey(owner);
        const notices = { ...state.notices };
        delete notices[key];
        return {
          notices,
          order: state.order.filter((candidate) => candidate !== key),
          announcement:
            state.announcement !== null &&
            feedbackOwnerKey(state.announcement.owner) ===
              feedbackOwnerKey(owner)
              ? null
              : state.announcement,
        };
      }),
    reset: () => set({ notices: {}, order: [], announcement: null }),
  }));
}

export const feedbackStore = createFeedbackStore();

export function useFeedbackStore<Selected>(
  selector: (state: FeedbackState) => Selected,
): Selected {
  return useStore(feedbackStore, selector);
}
