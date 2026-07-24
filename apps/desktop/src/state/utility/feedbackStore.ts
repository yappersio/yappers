import { useStore } from "zustand";
import { createStore, type StoreApi } from "zustand/vanilla";

import {
  feedbackOwnerKey,
  type FeedbackNotice,
  type FeedbackOwner,
} from "../../features/feedback/feedbackModel";

export interface FeedbackState {
  notices: Record<string, FeedbackNotice>;
  announcement: {
    owner: FeedbackOwner;
    text: string;
  } | null;
  publish(notice: FeedbackNotice, announcement: string): void;
  dismiss(owner: FeedbackOwner): void;
  reset(): void;
}

export type FeedbackStore = StoreApi<FeedbackState>;

export function createFeedbackStore(): FeedbackStore {
  return createStore<FeedbackState>()((set) => ({
    notices: {},
    announcement: null,
    publish: (notice, announcement) =>
      set((state) => ({
        notices: {
          ...state.notices,
          [feedbackOwnerKey(notice.owner)]: notice,
        },
        announcement: { owner: notice.owner, text: announcement },
      })),
    dismiss: (owner) =>
      set((state) => {
        const notices = { ...state.notices };
        delete notices[feedbackOwnerKey(owner)];
        return {
          notices,
          announcement:
            state.announcement !== null &&
            feedbackOwnerKey(state.announcement.owner) ===
              feedbackOwnerKey(owner)
              ? null
              : state.announcement,
        };
      }),
    reset: () => set({ notices: {}, announcement: null }),
  }));
}

export const feedbackStore = createFeedbackStore();

export function useFeedbackStore<Selected>(
  selector: (state: FeedbackState) => Selected,
): Selected {
  return useStore(feedbackStore, selector);
}
