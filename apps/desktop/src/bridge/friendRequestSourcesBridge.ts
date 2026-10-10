// Who may send this account a friend request (backlog item 7h). Mirrors the two Tauri
// commands registered from `src-tauri/src/friend_request_settings_commands.rs`, whose DTO
// lives in `src-tauri/src/state/friendship.rs`: `friend_request_sources`,
// `set_friend_request_sources`. Both switches are on by default; a request the setting does
// not allow is dropped on receipt like any other refusal.

import { invoke } from "@tauri-apps/api/core";

import { assertBoolean, exactKeys, record } from "./scopedValidation";

export interface FriendRequestSources {
  /** People who have my code. */
  withCode: boolean;
  /** Members of Spaces we share. */
  fromSpaces: boolean;
}

function parseFriendRequestSources(value: unknown): FriendRequestSources {
  const context = "Friend request sources response";
  const sources = record(value, context);
  exactKeys(sources, ["withCode", "fromSpaces"], context);
  assertBoolean(sources.withCode, `${context} withCode`);
  assertBoolean(sources.fromSpaces, `${context} fromSpaces`);
  return { withCode: sources.withCode, fromSpaces: sources.fromSpaces };
}

export async function friendRequestSources(): Promise<FriendRequestSources> {
  return parseFriendRequestSources(await invoke<unknown>("friend_request_sources"));
}

/** Keeps both switches; resolves to the setting as kept. */
export async function setFriendRequestSources(
  sources: FriendRequestSources,
): Promise<FriendRequestSources> {
  return parseFriendRequestSources(
    await invoke<unknown>("set_friend_request_sources", { sources }),
  );
}
