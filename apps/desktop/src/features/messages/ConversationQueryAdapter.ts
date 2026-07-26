import {
  getConversationPage,
  markConversationRead,
  type ConversationPageResponse,
  type MarkConversationReadResponse,
} from "../../bridge/backend";
import {
  conversationKey,
  conversationStore,
  type ConversationStore,
} from "./conversationStore";

export interface ConversationBridge {
  getPage(
    peerAccountId: string,
    beforeSeq: string | null,
  ): Promise<ConversationPageResponse>;
  markRead(
    peerAccountId: string,
    archiveSeq: string,
  ): Promise<MarkConversationReadResponse>;
}

const backendBridge: ConversationBridge = {
  getPage: getConversationPage,
  markRead: markConversationRead,
};

export class ConversationQueryAdapter {
  constructor(
    private readonly store: ConversationStore = conversationStore,
    private readonly bridge: ConversationBridge = backendBridge,
  ) {}

  async loadNewest(
    accountId: string,
    peerAccountId: string,
  ): Promise<boolean> {
    const state = this.store.getState();
    if (state.accountId === null) {
      state.activateAccount(accountId);
    } else if (state.accountId !== accountId) {
      return false;
    }
    const key = conversationKey(accountId, peerAccountId);
    const current = this.store.getState().entries[key];
    if (current?.window.mode === "archive") return false;
    if (
      current?.status === "loading" ||
      current?.status === "refreshing"
    ) {
      return false;
    }
    const strategy =
      current === undefined || current.window.pages.length === 0
        ? "replace"
        : "refresh";
    const generation = this.store.getState().beginNewest(key, strategy);
    try {
      const page = await this.bridge.getPage(peerAccountId, null);
      return this.store
        .getState()
        .applyNewest(key, generation, page, strategy);
    } catch {
      return this.store
        .getState()
        .failNewest(key, generation, "message_history_failed");
    }
  }

  async returnToNewest(
    accountId: string,
    peerAccountId: string,
  ): Promise<boolean> {
    if (this.store.getState().accountId !== accountId) return false;
    const key = conversationKey(accountId, peerAccountId);
    const current = this.store.getState().entries[key];
    if (
      current === undefined ||
      current.window.mode !== "archive" ||
      current.status === "loading" ||
      current.status === "refreshing"
    ) {
      return false;
    }
    const generation = this.store.getState().beginNewest(key, "replace");
    try {
      const page = await this.bridge.getPage(peerAccountId, null);
      return this.store
        .getState()
        .applyNewest(key, generation, page, "replace");
    } catch {
      return this.store
        .getState()
        .failNewest(key, generation, "message_history_failed");
    }
  }

  async loadOlder(
    accountId: string,
    peerAccountId: string,
  ): Promise<boolean> {
    if (this.store.getState().accountId !== accountId) return false;
    const key = conversationKey(accountId, peerAccountId);
    const cursor = this.store.getState().entries[key]?.nextBeforeSeq;
    if (cursor === null || cursor === undefined) return false;
    const generation = this.store.getState().beginOlder(key, cursor);
    try {
      const page = await this.bridge.getPage(peerAccountId, cursor);
      return this.store
        .getState()
        .applyOlder(key, generation, cursor, page);
    } catch {
      return this.store.getState().failOlder(key, generation, cursor);
    }
  }

  async markVisibleRead(
    accountId: string,
    peerAccountId: string,
    archiveSeq: string,
  ): Promise<boolean> {
    if (this.store.getState().accountId !== accountId) return false;
    const key = conversationKey(accountId, peerAccountId);
    const generation = this.store.getState().beginRead(key, archiveSeq);
    try {
      const response = await this.bridge.markRead(peerAccountId, archiveSeq);
      return this.store
        .getState()
        .applyRead(key, generation, archiveSeq, response);
    } catch {
      return this.store.getState().failRead(key, generation, archiveSeq);
    }
  }
}

export const conversationQueryAdapter = new ConversationQueryAdapter();
