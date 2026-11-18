// One account's switcher avatar: the host's cached image when it has one,
// initials otherwise, plus the attention or new-activity dot. The image is
// read once per slot and an object URL is kept for this mount.

import { useEffect, useState } from "react";

import { accountsAvatar, type AccountSlotEntry } from "../../../bridge/accountsBridge";
import { HubAvatar } from "../primitive/HubAvatar";

const cached = new Map<string, Promise<ArrayBuffer | null>>();

function avatarBytes(slot: string): Promise<ArrayBuffer | null> {
  let pending = cached.get(slot);
  if (pending === undefined) {
    pending = accountsAvatar(slot).catch(() => null);
    cached.set(slot, pending);
  }
  return pending;
}

export function AccountAvatar({
  entry,
  name,
  showState = true,
}: {
  entry: AccountSlotEntry;
  name: string;
  /** The attention/new-activity dot; the lock and startup screens show the avatar alone. */
  showState?: boolean;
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
      className="hub-has-scope hub-scope-accounts hub-has-part hub-part-avatar"
      aria-hidden="true"
    >
      <HubAvatar
        seed={entry.accountId ?? entry.slot}
        name={name}
        image={image}
        size="xs"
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
