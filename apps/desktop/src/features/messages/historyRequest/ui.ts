// #182: one dialog at a time, opened from the drawer row or the restore hint.
import { create } from "zustand";

interface HistoryRequestUi {
  open: { accountId: string; peerAccountId: string; name: string } | null;
  show(accountId: string, peerAccountId: string, name: string): void;
  close(): void;
}

export const useHistoryRequestUi = create<HistoryRequestUi>((set) => ({
  open: null,
  show(accountId, peerAccountId, name) {
    set({ open: { accountId, peerAccountId, name } });
  },
  close() {
    set({ open: null });
  },
}));
