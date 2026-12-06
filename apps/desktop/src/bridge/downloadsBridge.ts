import { invoke } from "@tauri-apps/api/core";
import { getAppSnapshot } from "./backend";
import { currentDeviceRevocation } from "./deviceRevocationBridge";
import { dmSharedContent, scopedSharedContent } from "./dmAttachmentsBridge";
import { scopedListSpaces } from "./scopedSpacesBridge";
import { scopedSpacesDashboard } from "./scopedSpacesDashboardBridge";
import { matchesSessionIdentity, type NativeSessionBinding } from "./sessionBinding";
import type { CurrentSession } from "../state/session/currentSession";
import { rememberLocalRemoval } from "../shared/files/localDownloadChoices";
import type { DownloadProgressReport } from "../features/downloads/downloadsStore";
import { array, assertClosedValue, assertSafeCount, assertScopedId, exactKeys, record } from "./scopedValidation";

export type DownloadTarget = { dm: [string, string, string] } | { space: [string, string, string, string] };
export interface DownloadRow {
  key: string; target: DownloadTarget; fileName: string; mediaType: string; plaintextBytes: number;
  sender: string; location: string; sentByYou: boolean; removable: boolean;
}
type Scope = { kind: "dm"; peer: string; label: string } | { kind: "space"; room: string; channel: string; label: string };
export interface DownloadScan {
  binding: NativeSessionBinding;
  next(): Promise<{ rows: DownloadRow[]; more: boolean; partial: boolean }>;
}

/** One bounded pass per user action. Empty pages keep their cursor; errors skip only that scope. */
export async function createDownloadScan(session: CurrentSession, dmLabel: string): Promise<DownloadScan> {
  const current = () => { if (!session.current()) throw { code: "download_changed" }; };
  current();
  const [snapshot, status] = await Promise.all([getAppSnapshot(), currentDeviceRevocation(session)]);
  current();
  const { revoked, reason, ...binding } = status;
  if (revoked || reason !== null || snapshot.account.state !== "ready" || !matchesSessionIdentity(binding, session) ||
    snapshot.account.accountId !== session.accountId) throw { code: "download_changed" };
  const account = snapshot.account;
  const names = new Map(account.contacts.map((contact) => [contact.accountId, contact.profile?.displayName ?? contact.accountId]));
  names.set(account.accountId, account.profile?.displayName ?? account.accountId);
  const scopes: Scope[] = account.contacts.map((contact) => ({ kind: "dm", peer: contact.accountId,
    label: `${dmLabel} · ${names.get(contact.accountId)}` }));
  const spaceReads = await Promise.allSettled([scopedListSpaces(), scopedSpacesDashboard(session.accountId)]);
  current();
  let partial = spaceReads.some((result) => result.status === "rejected");
  if (spaceReads[0].status === "fulfilled" && spaceReads[1].status === "fulfilled") {
    const spaceNames = new Map(spaceReads[0].value.spaces.map((space) => [space.spaceId, space.name]));
    for (const space of spaceReads[1].value) for (const channel of space.channels) {
      if (channel.channelType === "text") scopes.push({ kind: "space", room: space.spaceId,
        channel: channel.channelId, label: `${spaceNames.get(space.spaceId) ?? space.spaceId} · ${channel.name}` });
    }
  }
  let index = 0, kindIndex = 0, before: string | null = null;
  const advance = () => { before = null; if (++kindIndex === 2) { kindIndex = 0; index++; } };
  return { binding, async next() {
    const rows: DownloadRow[] = [];
    for (let pages = 0; pages < 4 && index < scopes.length && rows.length === 0; pages++) {
      current();
      const scope = scopes[index], kind = kindIndex === 0 ? "media" : "files";
      try {
        let next: string | null;
        if (scope.kind === "dm") {
          const page = await dmSharedContent(scope.peer, kind, before, 10);
          current(); next = page.nextBeforeSeq;
          for (const entry of page.entries) if (entry.item.kind === "attachment" && entry.item.attachment.state === "available") {
            const file = entry.item.attachment, own = entry.direction === "outgoing";
            const target: DownloadTarget = { dm: [scope.peer, entry.deliveryId, file.contentId] };
            rows.push({ ...file, target, key: JSON.stringify(target), location: scope.label,
              sender: names.get(own ? session.accountId : scope.peer) ?? scope.peer, sentByYou: own, removable: !own });
          }
        } else {
          const page = await scopedSharedContent(scope.room, scope.channel, kind, before, 10);
          current(); next = page.nextCursor;
          for (const entry of page.entries) if (entry.item.kind === "attachment" && entry.item.attachment.state === "available") {
            const file = entry.item.attachment, author = entry.originAccountId ?? entry.authorAccountId;
            const target: DownloadTarget = { space: [scope.room, scope.channel, entry.createOperationId, file.originOperationId] };
            rows.push({ ...file, target, key: JSON.stringify(target), location: scope.label,
              sender: names.get(author) ?? entry.authorDisplayName ?? author, sentByYou: author === session.accountId,
              removable: entry.originAccountId !== null && author !== session.accountId });
          }
        }
        if (next !== null && next === before) throw new Error("Shared-content cursor did not advance");
        if (next === null) advance(); else before = next;
      } catch {
        current(); partial = true; index++; kindIndex = 0; before = null;
      }
    }
    const result = { rows, more: index < scopes.length, partial };
    partial = false;
    return result;
  } };
}

export async function removeDownload(binding: NativeSessionBinding, row: DownloadRow): Promise<void> {
  const [kind, ids] = Object.entries(row.target)[0];
  const bytes = (id: string, index: number) => {
    const length = kind === "dm" && index === 1 ? 32 : 64;
    if (id.length !== length || !/^[0-9a-f]+$/u.test(id)) throw new Error("Invalid download selector");
    return Array.from({ length: length / 2 }, (_, offset) => Number.parseInt(id.slice(offset * 2, offset * 2 + 2), 16));
  };
  const target = { [kind]: ids.map(bytes) };
  rememberLocalRemoval(binding, `${kind}:${ids.at(-1)}`);
  await invoke("remove_download", { binding, target,
    expected: { fileName: row.fileName, mediaType: row.mediaType, plaintextBytes: row.plaintextBytes } });
}

/** The session's native binding, the one every download command names. */
export async function downloadBinding(session: CurrentSession): Promise<NativeSessionBinding> {
  const { revoked, reason, ...binding } = await currentDeviceRevocation(session);
  if (revoked || reason !== null || !matchesSessionIdentity(binding, session)) throw { code: "download_changed" };
  return binding;
}

export interface ContentCacheUsage { removableCount: number; removableBytes: number }
export interface ContentCacheCleared { removedCount: number; removedBytes: number; keptCount: number; keptOtherOwner: number; keptMirrored: number; keptFailed: number }

/** What the cache holds that clearing it would remove: other people's Space files on this device. */
export async function contentCacheUsage(binding: NativeSessionBinding): Promise<ContentCacheUsage> {
  const value = record(await invoke<unknown>("content_cache_usage", { binding }), "Content cache usage");
  exactKeys(value, ["removableCount", "removableBytes"], "Content cache usage");
  assertSafeCount(value.removableCount, "Content cache removable count");
  assertSafeCount(value.removableBytes, "Content cache removable bytes");
  return { removableCount: value.removableCount, removableBytes: value.removableBytes };
}

/** Removes other people's Space files from this device; DM files and own uploads stay. */
export async function clearContentCache(binding: NativeSessionBinding): Promise<ContentCacheCleared> {
  const value = record(await invoke<unknown>("clear_content_cache", { binding }), "Content cache clear");
  exactKeys(value, ["removedCount", "removedBytes", "keptCount", "keptOtherOwner", "keptMirrored", "keptFailed"], "Content cache clear");
  assertSafeCount(value.removedCount, "Content cache removed count");
  assertSafeCount(value.removedBytes, "Content cache removed bytes");
  assertSafeCount(value.keptCount, "Content cache kept count");
  assertSafeCount(value.keptOtherOwner, "Content cache kept by another owner");
  assertSafeCount(value.keptMirrored, "Content cache kept by a mirror");
  assertSafeCount(value.keptFailed, "Content cache kept after a failed removal");
  return {
    removedCount: value.removedCount, removedBytes: value.removedBytes, keptCount: value.keptCount,
    keptOtherOwner: value.keptOtherOwner, keptMirrored: value.keptMirrored, keptFailed: value.keptFailed,
  };
}

/**
 * The file downloads running now (test 0.0.1 #10): a DM file by its content id, a Space file by
 * its origin operation id, with the ciphertext bytes held so far.
 */
export async function attachmentDownloadProgress(): Promise<DownloadProgressReport[]> {
  return parseDownloadProgress(await invoke<unknown>("attachment_download_progress"));
}

export function parseDownloadProgress(value: unknown): DownloadProgressReport[] {
  return array(value, "Download progress").map((item) => {
    const report = record(item, "Download progress item");
    exactKeys(report, ["kind", "id", "receivedBytes", "totalBytes"], "Download progress item");
    assertClosedValue(report.kind, ["dm", "space"] as const, "Download progress kind");
    assertScopedId(report.id, "Download progress id");
    assertSafeCount(report.receivedBytes, "Download progress received bytes");
    assertSafeCount(report.totalBytes, "Download progress total bytes");
    return { kind: report.kind, id: report.id, receivedBytes: report.receivedBytes, totalBytes: report.totalBytes };
  });
}
