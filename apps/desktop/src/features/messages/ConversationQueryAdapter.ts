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
import { clearSystemNotifications } from "../../bridge/notificationBridge";
import { conversationRowsStale } from "./conversationWindow";
import { dmPlaceholderStore, loadDmPlaceholders } from "./dmPlaceholderStore";
import { reportReadReceipt } from "../../state/deviceActivity";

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

/** The page around a DM holds half a backend page (50) newer than it and the rest older. */
const AROUND_NEWER = 25;
const AROUND_OLDER = 24;

/**
 * Reads one conversation's pages into `ConversationStore`. Audit FE-01: a change notice for a
 * conversation names no DM, so it marks the loaded rows stale (`markChanged`), reads the newest
 * page of a tail window, and reads again the page around the reader's top row when rows there
 * are stale -- in an archive window too, which reads no newest page. The reader's own edit reads
 * the page around its DM. A row the reader comes to later (`noteReader`) is read again then.
 */
export class ConversationQueryAdapter {
  private readonly visible = new Map<
    string,
    { accountId: string; peerAccountId: string; readers: number; release(): void }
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
  private readonly replacements = new Map<string, {
    generation: number;
    supersede(result: Promise<boolean>): void;
  }>();
  /** The reader's top row (a delivery id) per conversation, null while it follows the newest. */
  private readonly readers = new Map<string, string | null>();
  /** One read of the reader's rows in flight per conversation, plus one trailing. */
  private readonly revalidations = new Map<string, { promise: Promise<void>; again: boolean }>();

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
    if (this.running.has(key) && invalidationRevision !== undefined) {
      return this.refreshNewest(accountId, peerAccountId);
    }
    if (current?.status === "loading" || current?.status === "refreshing") {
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
    const load = this.fetchNewest(key, peerAccountId, generation, strategy,
      invalidationRevision ?? this.staleRevision.get(key));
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
    if (flight === undefined) {
      const revision = this.staleRevision.get(key);
      const applied = this.store.getState().entries[key]?.newestInvalidationRevision ?? -1;
      return this.loadNewest(accountId, peerAccountId,
        revision !== undefined && revision > applied ? revision : undefined);
    }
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
   * Reads the newest page for the notification and unread watchers (D4-03). A conversation not on
   * screen whose window stands apart from the newest end (a jump to an old message the reader then
   * left) goes back to it, or its new DMs would never be looked at; one on screen keeps the
   * reader's place.
   */
  refreshForNotice(accountId: string, peerAccountId: string): Promise<boolean> {
    const key = conversationKey(accountId, peerAccountId);
    const current = this.store.getState().entries[key];
    return current?.window.mode === "archive" && !this.visible.has(key)
      ? this.returnToNewest(accountId, peerAccountId)
      : this.refreshNewest(accountId, peerAccountId);
  }

  /**
   * Reads the newest page after the reader's own send was confirmed. A window standing apart from
   * the newest end (a jump to an old message, `archive`) goes back to it first, or the message
   * would never show.
   */
  refreshAfterSend(accountId: string, peerAccountId: string, followDetached = true): Promise<boolean> {
    const current = this.store.getState().entries[conversationKey(accountId, peerAccountId)];
    return followDetached && current?.window.mode === "archive"
      ? this.returnToNewest(accountId, peerAccountId)
      : this.refreshNewest(accountId, peerAccountId);
  }

  /**
   * After the reader's own edit of a DM was accepted: the newest page, then the page around the
   * DM, which may lie on an older page or in an archive window (audit FE-01).
   */
  async refreshAfterChange(
    accountId: string,
    peerAccountId: string,
    deliveryId: string,
  ): Promise<boolean> {
    await this.refreshNewest(accountId, peerAccountId);
    return this.readAround(accountId, peerAccountId, deliveryId);
  }

  /**
   * The reader's top row in the conversation's timeline (`HubTimeline`'s `onReaderRow`), or null
   * while it follows the window's newest DM; stale rows around it are read again.
   */
  noteReader(accountId: string, peerAccountId: string, deliveryId: string | null): void {
    const key = conversationKey(accountId, peerAccountId);
    if (this.readers.get(key) === deliveryId) return;
    this.readers.set(key, deliveryId);
    void this.revalidateReader(accountId, peerAccountId);
  }

  /**
   * Reads again the page around the reader's top row when a row there was read before the
   * conversation's last change notice. A reader following the newest DM of a tail window needs
   * nothing (the newest page is read with every notice); one at the bottom of an archive window
   * reads the page around its newest DM, which no newest page covers. Coalesced per conversation.
   */
  revalidateReader(accountId: string, peerAccountId: string): Promise<void> {
    const key = conversationKey(accountId, peerAccountId);
    const running = this.revalidations.get(key);
    if (running !== undefined) {
      running.again = true;
      return running.promise;
    }
    const flight = { promise: Promise.resolve(), again: false };
    // Registered before it runs: a check that ends at once must still find (and drop) its flight.
    this.revalidations.set(key, flight);
    flight.promise = (async () => {
      try {
        do {
          flight.again = false;
          const state = this.store.getState();
          const entry = state.entries[key];
          if (entry === undefined || state.accountId !== accountId) continue;
          const row =
            this.readers.get(key) ??
            (entry.window.mode === "archive" ? (entry.messages[0]?.deliveryId ?? null) : null);
          if (row === null) continue;
          const index = entry.messages.findIndex((message) => message.deliveryId === row);
          if (index < 0 || !conversationRowsStale(entry.window, index, AROUND_NEWER, AROUND_OLDER)) {
            continue;
          }
          await this.readAround(accountId, peerAccountId, row);
        } while (flight.again);
      } finally {
        this.revalidations.delete(key);
      }
    })();
    return flight.promise;
  }

  /** Reads the page around one loaded DM and merges it into the window by position. */
  private async readAround(
    accountId: string,
    peerAccountId: string,
    deliveryId: string,
  ): Promise<boolean> {
    const state = this.store.getState();
    const key = conversationKey(accountId, peerAccountId);
    const entry = state.entries[key];
    if (
      state.accountId !== accountId ||
      entry === undefined ||
      this.bridge.getAround === undefined ||
      !entry.messages.some((message) => message.deliveryId === deliveryId)
    ) {
      return false;
    }
    const generation = this.store.getState().beginRevalidate(key);
    if (generation === null) return false;
    try {
      const page = await this.bridge.getAround(peerAccountId, deliveryId);
      if (this.store.getState().accountId !== accountId) return false;
      return this.store.getState().applyRevalidation(key, generation, page);
    } catch {
      // Gone (deleted, cleared) or unreadable now: the next read of its range tells.
      return false;
    }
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
    const held = this.visible.get(key);
    const state = this.store.getState();
    if (state.accountId === null) state.activateAccount(accountId);
    else if (state.accountId !== accountId) return Promise.resolve(false);
    this.visible.set(key, { accountId, peerAccountId, readers: (held?.readers ?? 0) + 1,
      release: held?.release ?? this.store.getState().retain(key) });
    if (held !== undefined) return this.running.get(key) ?? Promise.resolve(true);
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
    const held = this.visible.get(key);
    if (held === undefined) return;
    if (held.readers > 1) { this.visible.set(key, { ...held, readers: held.readers - 1 }); return; }
    this.visible.delete(key);
    queueMicrotask(() => {
      if (!this.visible.has(key)) {
        this.store.getState().cancelNewest(key);
        this.readers.delete(key);
      }
      held.release();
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
    // Before the newest page is read, so what it returns is fresh and the older rows are not.
    if (this.store.getState().accountId === accountId) this.store.getState().markChanged(key);
    if (!this.visible.has(key)) return Promise.resolve(false);
    return this.loadNewest(accountId, peerAccountId, revision).then((loaded) => {
      void this.revalidateReader(accountId, peerAccountId);
      return loaded;
    });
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
    // A full notice can have changed any conversation: hidden ones are read again when shown.
    const state = this.store.getState();
    if (state.accountId === accountId) {
      for (const key of Object.keys(state.entries)) state.markChanged(key);
    }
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

  /** Extend a detached history window without skipping the messages between it and the live tail. */
  async loadNewer(accountId: string, peerAccountId: string): Promise<boolean> {
    const state = this.store.getState();
    const key = conversationKey(accountId, peerAccountId);
    const entry = state.entries[key];
    if (state.accountId !== accountId || entry?.window.mode !== "archive" ||
        entry.status !== "ready" || entry.older.status === "loading") return false;
    const edge = entry.messages[0];
    if (!edge || !this.bridge.getAround) return this.returnToNewest(accountId, peerAccountId);
    const generation = state.beginNewest(key, "newer");
    if (generation === null) return false;
    try {
      const page = await this.bridge.getAround(peerAccountId, edge.deliveryId);
      const applied = this.store.getState().applyAround(key, generation, page);
      if (applied) this.refreshAfterTailAttachment(accountId, peerAccountId, generation);
      return applied;
    } catch (error) {
      return this.store.getState().failNewest(key, generation, commandErrorCode(error));
    }
  }

  async returnToNewest(
    accountId: string,
    peerAccountId: string,
  ): Promise<boolean> {
    if (this.store.getState().accountId !== accountId) return false;
    const key = conversationKey(accountId, peerAccountId);
    const current = this.store.getState().entries[key];
    if (current === undefined || current.clear.status === "pending") return false;
    if (current.window.mode !== "archive") {
      // A quote read can still be pending while the live page is on screen.
      this.store.getState().cancelOlder(key);
      if (current.newestStrategy === "around") this.store.getState().cancelNewest(key);
      return true;
    }
    const previous = this.replacements.get(key);
    const generation = this.store.getState().beginNewest(key, "replace");
    if (generation === null) return false;
    // Confirmation may need a fresh read while a return to newest is in flight.
    // The caller waiting to follow newest now owns the winning read's outcome.
    let supersede!: (result: Promise<boolean>) => void;
    const replacement = new Promise<{ result: Promise<boolean> }>((resolve) => {
      supersede = (result) => resolve({ result });
    });
    const request = { generation, supersede };
    this.replacements.set(key, request);
    const result = Promise.race([this.readReplacement(key, accountId, peerAccountId, generation), replacement])
      .then((outcome) => typeof outcome === "boolean" ? outcome : outcome.result);
    if (current.newestStrategy === "replace" && previous?.generation === current.newestGeneration) {
      previous.supersede(result);
    }
    try {
      return await result;
    } finally {
      if (this.replacements.get(key) === request) this.replacements.delete(key);
    }
  }

  private async readReplacement(
    key: string,
    accountId: string,
    peerAccountId: string,
    generation: number,
  ): Promise<boolean> {
    try {
      const page = await this.bridge.getPage(peerAccountId, null);
      const applied = this.store
        .getState()
        .applyNewest(key, generation, page, "replace");
      if (applied) this.refreshAfterTailAttachment(accountId, peerAccountId, generation);
      return applied;
    } catch (error) {
      return this.store
        .getState()
        .failNewest(key, generation, commandErrorCode(error));
    }
  }

  private refreshAfterTailAttachment(
    accountId: string,
    peerAccountId: string,
    generation: number,
  ): void {
    // Invalidations in the archive defer newest reads until a winning request attaches the tail.
    const latest = this.store.getState().entries[conversationKey(accountId, peerAccountId)];
    if (
      latest?.newestGeneration === generation &&
      latest.window.mode === "tail" &&
      (latest.window.changedAt ?? 0) > generation
    ) {
      void this.refreshNewest(accountId, peerAccountId);
    }
  }

  async loadOlder(
    accountId: string,
    peerAccountId: string,
  ): Promise<boolean> {
    if (this.store.getState().accountId !== accountId) return false;
    const key = conversationKey(accountId, peerAccountId);
    const current = this.store.getState().entries[key];
    if (current?.clear.status === "pending" || (current?.newestStrategy && current.newestStrategy !== "refresh")) return false;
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
      const beforeRead = this.store.getState().entries[key]?.readThroughSeq;
      const applied = this.store
        .getState()
        .applyRead(key, generation, archiveSeq, response);
      if (applied && this.store.getState().entries[key]?.readThroughSeq !== beforeRead) {
        reportReadReceipt(peerAccountId);
        void clearSystemNotifications({ accountId, target: { kind: "direct", peerAccountId } })
          .catch(() => undefined);
      }
      return applied;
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
