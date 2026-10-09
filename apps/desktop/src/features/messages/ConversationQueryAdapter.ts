import {
  commandErrorCode,
  getConversationPage,
  getConversationPageAround,
  type ConversationAroundResponse,
  markConversationRead,
  type ConversationPageResponse,
  type MarkConversationReadResponse,
} from "../../bridge/backend";
import {
  conversationKey,
  conversationStore,
  type ConversationStore,
} from "./conversationStore";
import { dmPlaceholderStore, loadDmPlaceholders } from "./dmPlaceholderStore";

export interface ConversationBridge {
  getAround?(peerAccountId: string, deliveryId: string): Promise<ConversationAroundResponse>;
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
  getAround: getConversationPageAround,
  markRead: markConversationRead,
};

export class ConversationQueryAdapter {
  private readonly visible = new Map<
    string,
    { accountId: string; peerAccountId: string }
  >();
  private readonly staleRevision = new Map<string, number>();
  private readonly reactionRefreshes = new Map<string, object>();
  /** The newest-page load running per conversation. */
  private readonly running = new Map<string, Promise<boolean>>();
  /**
   * One trailing load per conversation for the requests that came while a
   * load ran (MC3 finding F1-a: coalesce, never skip), so a confirmed send
   * shows without waiting for an unrelated event.
   */
  private readonly trailing = new Map<string, Promise<boolean>>();

  /**
   * `readPlaceholders` reads the conversation's parked DMs beside each newest-page load, so the
   * invalidation a parked DM raises shows its line.
   */
  constructor(
    private readonly store: ConversationStore = conversationStore,
    private readonly bridge: ConversationBridge = backendBridge,
    private readonly readPlaceholders: (key: string, peerAccountId: string) => void = () => {},
  ) {}

  async loadNewest(
    accountId: string,
    peerAccountId: string,
    invalidationRevision?: number,
  ): Promise<boolean> {
    const state = this.store.getState();
    if (state.accountId === null) {
      state.activateAccount(accountId);
    } else if (state.accountId !== accountId) {
      return false;
    }
    const key = conversationKey(accountId, peerAccountId);
    const current = this.store.getState().entries[key];
    if (current?.clear.status === "pending") return false;
    if (current?.window.mode === "archive") return false;
    if (
      invalidationRevision === undefined &&
      (current?.status === "loading" || current?.status === "refreshing")
    ) {
      return false;
    }
    const strategy =
      current === undefined || current.window.pages.length === 0
        ? "replace"
        : "refresh";
    const generation = this.store
      .getState()
      .beginNewest(key, strategy, invalidationRevision);
    if (generation === null) return false;
    const load = this.fetchNewest(key, peerAccountId, generation, strategy, invalidationRevision);
    this.running.set(key, load);
    void load.then(() => {
      if (this.running.get(key) === load) this.running.delete(key);
    });
    return load;
  }

  private async fetchNewest(
    key: string,
    peerAccountId: string,
    generation: number,
    strategy: "refresh" | "replace",
    invalidationRevision: number | undefined,
  ): Promise<boolean> {
    this.readPlaceholders(key, peerAccountId);
    try {
      const page = await this.bridge.getPage(peerAccountId, null);
      const applied = this.store
        .getState()
        .applyNewest(key, generation, page, strategy);
      if (
        applied &&
        invalidationRevision !== undefined &&
        (this.staleRevision.get(key) ?? -1) <= invalidationRevision
      ) {
        this.staleRevision.delete(key);
      }
      return applied;
    } catch (error) {
      return this.store
        .getState()
        .failNewest(key, generation, commandErrorCode(error));
    }
  }

  /**
   * Reads the newest page after the conversation changed (a confirmed send):
   * coalesced like the channels' loader (MC3 finding F1-a), never skipped.
   * While a load runs, every such request shares one trailing load after
   * it, so what changed is shown without waiting for an unrelated event.
   */
  refreshNewest(accountId: string, peerAccountId: string): Promise<boolean> {
    const key = conversationKey(accountId, peerAccountId);
    const flight = this.running.get(key);
    if (flight === undefined) return this.loadNewest(accountId, peerAccountId);
    let trailing = this.trailing.get(key);
    if (trailing === undefined) {
      trailing = flight.then(() => {
        this.trailing.delete(key);
        return this.refreshNewest(accountId, peerAccountId);
      });
      this.trailing.set(key, trailing);
    }
    return trailing;
  }

  /**
   * Reads the newest page after the reader's own send was confirmed. A window standing apart from
   * the newest end (a jump to an old message, `archive`) goes back to it first, or the message
   * would never show.
   */
  refreshAfterSend(accountId: string, peerAccountId: string): Promise<boolean> {
    const current = this.store.getState().entries[conversationKey(accountId, peerAccountId)];
    return current?.window.mode === "archive"
      ? this.returnToNewest(accountId, peerAccountId)
      : this.refreshNewest(accountId, peerAccountId);
  }

  /** Refresh one loaded reaction target without replacing its page or jumping to the tail. */
  async refreshReactionTarget(accountId: string, peerAccountId: string, deliveryId: string): Promise<boolean> {
    const state = this.store.getState();
    const key = conversationKey(accountId, peerAccountId);
    const expected = state.entries[key];
    if (state.accountId !== accountId || expected === undefined || expected.clear.status === "pending" ||
        !expected.messages.some((row) => row.deliveryId === deliveryId) || this.bridge.getAround === undefined) return false;
    const targetKey = `${key}:${deliveryId}`;
    const token = {};
    this.reactionRefreshes.set(targetKey, token);
    try {
      const page = await this.bridge.getAround(peerAccountId, deliveryId);
      if (this.reactionRefreshes.get(targetKey) !== token) return false;
      return this.store.getState().applyReactionTarget(key, expected, deliveryId, page);
    } catch { return false; }
    finally {
      if (this.reactionRefreshes.get(targetKey) === token) this.reactionRefreshes.delete(targetKey);
    }
  }

  open(accountId: string, peerAccountId: string): Promise<boolean> {
    const key = conversationKey(accountId, peerAccountId);
    this.visible.set(key, { accountId, peerAccountId });
    const staleRevision = this.staleRevision.get(key);
    const appliedRevision =
      this.store.getState().entries[key]?.newestInvalidationRevision ?? -1;
    return this.loadNewest(
      accountId,
      peerAccountId,
      staleRevision !== undefined && staleRevision > appliedRevision
        ? staleRevision
        : undefined,
    );
  }

  close(accountId: string, peerAccountId: string) {
    const key = conversationKey(accountId, peerAccountId);
    this.visible.delete(key);
    queueMicrotask(() => {
      if (!this.visible.has(key)) {
        this.store.getState().cancelNewest(key);
      }
    });
  }

  invalidateNewest(
    accountId: string,
    peerAccountId: string,
    revision: number,
  ): Promise<boolean> {
    const key = conversationKey(accountId, peerAccountId);
    this.pruneStaleRevisions();
    if (
      !this.visible.has(key) &&
      this.store.getState().entries[key] === undefined
    ) {
      return Promise.resolve(false);
    }
    this.staleRevision.set(
      key,
      Math.max(this.staleRevision.get(key) ?? -1, revision),
    );
    if (!this.visible.has(key)) return Promise.resolve(false);
    return this.loadNewest(accountId, peerAccountId, revision);
  }

  private pruneStaleRevisions() {
    const entries = this.store.getState().entries;
    for (const key of this.staleRevision.keys()) {
      if (entries[key] === undefined) this.staleRevision.delete(key);
    }
  }

  async invalidateVisible(
    accountId: string,
    revision: number,
  ): Promise<void> {
    await Promise.all(
      [...this.visible.values()]
        .filter((entry) => entry.accountId === accountId)
        .map((entry) =>
          this.invalidateNewest(
            entry.accountId,
            entry.peerAccountId,
            revision,
          ),
        ),
    );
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
      current.clear.status === "pending" ||
      current.window.mode !== "archive" ||
      current.status === "loading" ||
      current.status === "refreshing"
    ) {
      return false;
    }
    const generation = this.store.getState().beginNewest(key, "replace");
    if (generation === null) return false;
    try {
      const page = await this.bridge.getPage(peerAccountId, null);
      return this.store
        .getState()
        .applyNewest(key, generation, page, "replace");
    } catch (error) {
      return this.store
        .getState()
        .failNewest(key, generation, commandErrorCode(error));
    }
  }

  async loadOlder(
    accountId: string,
    peerAccountId: string,
  ): Promise<boolean> {
    if (this.store.getState().accountId !== accountId) return false;
    const key = conversationKey(accountId, peerAccountId);
    const current = this.store.getState().entries[key];
    if (current?.clear.status === "pending") return false;
    const cursor = current?.nextBeforeSeq;
    if (cursor === null || cursor === undefined) return false;
    const generation = this.store.getState().beginOlder(key, cursor);
    if (generation === null) return false;
    try {
      const page = await this.bridge.getPage(peerAccountId, cursor);
      return this.store
        .getState()
        .applyOlder(key, generation, cursor, page);
    } catch (error) {
      return this.store
        .getState()
        .failOlder(key, generation, cursor, commandErrorCode(error));
    }
  }

  async markVisibleRead(
    accountId: string,
    peerAccountId: string,
    archiveSeq: string,
  ): Promise<boolean> {
    if (this.store.getState().accountId !== accountId) return false;
    const key = conversationKey(accountId, peerAccountId);
    const current = this.store.getState().entries[key];
    if (current?.clear.status === "pending") return false;
    const generation = this.store.getState().beginRead(key, archiveSeq);
    if (generation === null) return false;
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

export const conversationQueryAdapter = new ConversationQueryAdapter(
  conversationStore,
  backendBridge,
  (key, peerAccountId) => void loadDmPlaceholders(dmPlaceholderStore, key, peerAccountId),
);
