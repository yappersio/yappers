// One account's switcher avatar: the host's cached image when it has one,
// initials otherwise, plus the attention or new-activity dot. The image is
// read once per slot and an object URL is kept for this mount.

import { useEffect, useState } from "react";

import { accountsAvatar, type AccountSlotEntry } from "../../../bridge/accountsBridge";
import { BoundedLruCache } from "../../cache/boundedLruCache";
import { HubAvatar, type HubAvatarSize } from "../primitive/HubAvatar";

/**
 * The avatar of a two-line account row, where the row title and its caption are
 * one 40 px block: the startup picker, Settings › Accounts and the switcher all
 * use it, so an account looks the same wherever it is listed.
 */
export const ACCOUNT_ROW_AVATAR_SIZE = "xl" as const satisfies HubAvatarSize;

export const ACCOUNT_AVATAR_CACHE_MAX_ENTRIES = 16;
export const ACCOUNT_AVATAR_CACHE_MAX_BYTES = 4 * 1024 * 1024;

const cached = new BoundedLruCache<ArrayBuffer | null>({
  maxEntries: ACCOUNT_AVATAR_CACHE_MAX_ENTRIES,
  maxBytes: ACCOUNT_AVATAR_CACHE_MAX_BYTES,
  sizeOf: (bytes) => (bytes === null ? 16 : bytes.byteLength),
});
const pendingLoads = new Map<string, Promise<ArrayBuffer | null>>();

function avatarBytes(slot: string): Promise<ArrayBuffer | null> {
  const known = cached.get(slot);
  if (known !== undefined) return Promise.resolve(known);
  let pending = pendingLoads.get(slot);
  if (pending === undefined) {
    pending = accountsAvatar(slot).catch(() => null).then((bytes) => {
      cached.set(slot, bytes);
      pendingLoads.delete(slot);
      return bytes;
    });
    pendingLoads.set(slot, pending);
  }
  return pending;
}

export function AccountAvatar({
  entry,
  name,
  showState = true,
  size = "xs",
}: {
  entry: AccountSlotEntry;
  name: string;
  /** The attention/new-activity dot; the lock and startup screens show the avatar alone. */
  showState?: boolean;
  /** `xs` for a one-line chooser; `ACCOUNT_ROW_AVATAR_SIZE` for a two-line account row. */
  size?: HubAvatarSize;
}) {
  const [image, setImage] = useState<string | null>(null);

  useEffect(() => {
    if (!entry.hasAvatar) {
      setImage(null);
      return undefined;
    }
    let current = true;
    let url: string | null = null;
    void avatarBytes(entry.slot).then((bytes) => {
      if (!current || bytes === null) return;
      url = URL.createObjectURL(new Blob([bytes]));
      setImage(url);
    });
    return () => {
      current = false;
      if (url !== null) URL.revokeObjectURL(url);
    };
  }, [entry.hasAvatar, entry.slot]);

  const dot = !showState ? null : entry.state === "attention" ? "attention" : entry.pushWaiting ? "waiting" : null;
  return (
    <span
      data-scope="accounts"
      data-part="avatar"
      data-state={dot ?? undefined}
      data-size={size}
      className="hub-has-scope hub-scope-accounts hub-has-part hub-part-avatar"
      aria-hidden="true"
    >
      <HubAvatar
        seed={entry.accountId ?? entry.slot}
        name={name}
        image={image}
        size={size}
        standalone={false}
      />
      {dot !== null && (
        <span
          data-scope="accounts"
          data-part="dot"
          data-tone={dot}
          className="hub-has-scope hub-scope-accounts hub-has-part hub-part-dot"
        />
      )}
    </span>
  );
}
