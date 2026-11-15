// 0.0.1 test #171: the content-free facts the lock screen may show while the
// app is locked. The host reads local, unencrypted metadata only (mirror
// prefs, held-backup rows, the connection mode); no name or message crosses.

import { invoke } from "@tauri-apps/api/core";

import { assertBoolean, assertSafeCount, exactKeys, record, U32_MAX } from "./scopedValidation";

export interface LockIndicators {
  /** Spaces this device keeps available for their members. */
  mirroredSpaces: number;
  /** Friends whose encrypted backup this device holds. */
  heldBackups: number;
  /** The account sends everything through relays (privacy mode). */
  privateMode: boolean;
}

const KEYS = ["mirroredSpaces", "heldBackups", "privateMode"] as const;

export async function readLockIndicators(): Promise<LockIndicators> {
  const value = record(await invoke<unknown>("lock_indicators"), "Lock indicators");
  exactKeys(value, [...KEYS], "Lock indicators");
  assertSafeCount(value.mirroredSpaces, "Lock indicators mirroredSpaces", U32_MAX);
  assertSafeCount(value.heldBackups, "Lock indicators heldBackups", U32_MAX);
  assertBoolean(value.privateMode, "Lock indicators privateMode");
  return value as unknown as LockIndicators;
}
