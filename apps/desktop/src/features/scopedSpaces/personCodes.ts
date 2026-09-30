// Who each code for one person is for (test round 1, wave 3, T29f). The backend keeps a Space code
// with the invite it stands for but not with the account that invite names, so the device that made
// the code writes the pair down: one strict JSON document in `hub.spaceCodePeople.v1`, read when the
// invite dialog lists a Space's codes. It is keyed by the invite's operation id, which the signed
// Space log holds anyway, so no code sits in storage. An entry ends with its invite (an expired,
// cancelled or revoked one is dropped the next time its Space's codes are read), and the document
// is bounded. A code made on another device, or before this document existed, has no entry and is
// listed without a person.

import type { SpaceShortCode } from "../../bridge/shortCodesBridge";

const VERSION = 1;
const PERSON_CODES_STORAGE_KEY = "hub.spaceCodePeople.v1";
const MAX_ENTRIES = 256;

/** The person one invite was made for, and which Space's invite it is. */
export interface PersonCodeEntry {
  accountId: string;
  spaceId: string;
  expiresAtMs: number;
}

/** The entries by the invite's operation id. */
export type PersonCodeBook = Readonly<Record<string, PersonCodeEntry>>;

/** A code for one person as the invite dialog lists it: `accountId` is null when it was not written down. */
export interface PersonCode {
  code: SpaceShortCode;
  accountId: string | null;
}

export const EMPTY_PERSON_CODE_BOOK: PersonCodeBook = {};

function isEntry(value: unknown): value is PersonCodeEntry {
  if (typeof value !== "object" || value === null) return false;
  const entry = value as Record<string, unknown>;
  return (
    typeof entry.accountId === "string" &&
    typeof entry.spaceId === "string" &&
    typeof entry.expiresAtMs === "number" &&
    Number.isSafeInteger(entry.expiresAtMs)
  );
}

/** The book a stored document holds; anything that is not this document's strict form is no book. */
export function parsePersonCodeBook(serialized: string | null): PersonCodeBook {
  if (serialized === null) return EMPTY_PERSON_CODE_BOOK;
  let parsed: unknown;
  try {
    parsed = JSON.parse(serialized);
  } catch {
    return EMPTY_PERSON_CODE_BOOK;
  }
  if (typeof parsed !== "object" || parsed === null) return EMPTY_PERSON_CODE_BOOK;
  const document = parsed as Record<string, unknown>;
  if (
    document.version !== VERSION ||
    Object.keys(document).length !== 2 ||
    typeof document.people !== "object" ||
    document.people === null
  ) {
    return EMPTY_PERSON_CODE_BOOK;
  }
  const book: Record<string, PersonCodeEntry> = {};
  for (const [operationId, entry] of Object.entries(document.people)) {
    if (isEntry(entry)) {
      book[operationId] = {
        accountId: entry.accountId,
        spaceId: entry.spaceId,
        expiresAtMs: entry.expiresAtMs,
      };
    }
  }
  return book;
}

export function serializePersonCodeBook(book: PersonCodeBook): string {
  return JSON.stringify({ version: VERSION, people: book });
}

/**
 * `book` with the invite `code` stands for written down for `accountId`; past the bound, the
 * entries that end first go. A code that stands for no invite (a join link's) changes nothing.
 */
export function rememberPersonCode(
  book: PersonCodeBook,
  code: SpaceShortCode,
  accountId: string,
): PersonCodeBook {
  if (code.inviteOperationId === null) return book;
  const next: Record<string, PersonCodeEntry> = {
    ...book,
    [code.inviteOperationId]: { accountId, spaceId: code.spaceId, expiresAtMs: code.expiresAtMs },
  };
  const invites = Object.keys(next);
  if (invites.length <= MAX_ENTRIES) return next;
  const byEnd = invites.sort((left, right) => next[left].expiresAtMs - next[right].expiresAtMs);
  for (const dropped of byEnd.slice(0, invites.length - MAX_ENTRIES)) delete next[dropped];
  return next;
}

/**
 * `book` after reading `spaceId`'s live codes: its entries that ended by `nowMs`, and its entries
 * for `spaceId` whose invite no live code stands for any more (revoked, or cancelled), are gone.
 */
export function pruneRecordedPersonCodes(
  book: PersonCodeBook,
  spaceId: string,
  live: readonly SpaceShortCode[],
  nowMs: number,
): PersonCodeBook {
  const liveInvites = new Set(live.map((code) => code.inviteOperationId));
  const kept: Record<string, PersonCodeEntry> = {};
  for (const [operationId, entry] of Object.entries(book)) {
    if (entry.expiresAtMs <= nowMs) continue;
    if (entry.spaceId === spaceId && !liveInvites.has(operationId)) continue;
    kept[operationId] = entry;
  }
  return Object.keys(kept).length === Object.keys(book).length ? book : kept;
}

/**
 * The live codes that stand for one person's invite, newest first, each with the person written
 * down for it (pure): a join link's code has no invite and is not listed.
 */
export function personCodesOf(book: PersonCodeBook, live: readonly SpaceShortCode[]): PersonCode[] {
  return live
    .filter((code) => code.inviteOperationId !== null)
    .map((code) => ({ code, accountId: book[code.inviteOperationId ?? ""]?.accountId ?? null }))
    .sort((left, right) => right.code.expiresAtMs - left.code.expiresAtMs);
}

function storage(): Storage | null {
  try {
    return window.localStorage;
  } catch {
    return null;
  }
}

/** The stored book; empty where storage is missing or unreadable. */
export function loadPersonCodeBook(): PersonCodeBook {
  try {
    return parsePersonCodeBook(storage()?.getItem(PERSON_CODES_STORAGE_KEY) ?? null);
  } catch {
    return EMPTY_PERSON_CODE_BOOK;
  }
}

/** Stores `book`; a full or blocked storage loses the names, not the codes. */
export function savePersonCodeBook(book: PersonCodeBook): void {
  try {
    storage()?.setItem(PERSON_CODES_STORAGE_KEY, serializePersonCodeBook(book));
  } catch {
    // The codes still work; they are listed without a person.
  }
}
