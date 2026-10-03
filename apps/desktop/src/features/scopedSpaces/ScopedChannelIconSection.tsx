import "./roleLook.css";

import { useEffect, useRef, useState } from "react";

import { useI18n } from "../../i18n/I18nProvider";

import { ScopedIconField } from "./ScopedIconField";
import { channelIconSaveNeeded, setScopedChannelIconAction } from "./scopedChannelIconActions";
import { scopedSpaceQueryStore } from "./scopedSpaceQueryStore";

/**
 * A channel's Icon section in its settings (test round 1, T19), for an account holding
 * `manage_channels`: the icon shown before the channel's name, and the picker to change or remove
 * it. A choice saves at once. While it saves the field shows the choice with "Saving the icon..."
 * and is locked, so a second click cannot start a second save; a typed refusal (the permission
 * lost, the channel deleted meanwhile, no network) puts the real icon back and says why. `icon` is
 * the channel's icon from the Space's channel list, which the save refetches, so an icon another
 * device set meanwhile is what shows once the list comes back. The settings panel keys this by
 * channel, so nothing pending for one channel is shown for the next.
 */
export function ScopedChannelIconSection({
  spaceId,
  channelId,
  icon,
}: {
  spaceId: string;
  channelId: string;
  icon: string | null;
}) {
  const { messages } = useI18n();
  const form = messages.createForms;
  // The choice being saved: pending intent, never a proven outcome.
  const [saving, setSaving] = useState<{ icon: string | null } | null>(null);
  const [errorCode, setErrorCode] = useState<string | null>(null);
  const mounted = useRef(true);
  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);

  async function choose(next: string | null) {
    if (!channelIconSaveNeeded(saving, next, icon)) return;
    setSaving({ icon: next });
    setErrorCode(null);
    const result = await setScopedChannelIconAction(scopedSpaceQueryStore, spaceId, channelId, next);
    if (!mounted.current) return;
    setSaving(null);
    if (!result.ok) setErrorCode(result.errorCode);
  }

  return (
    <section data-scope="channel-icon" data-part="root" aria-label={form.channelIconLabel}
      className="hub-has-scope hub-scope-channel-icon hub-has-part hub-part-root"
    >
      <h3 data-scope="channel-icon" data-part="title"
        className="hub-has-scope hub-scope-channel-icon hub-has-part hub-part-title"
      >
        {form.channelIconLabel}
      </h3>
      <ScopedIconField
        value={saving === null ? icon : saving.icon}
        onValueChange={(next) => void choose(next)}
        disabled={saving !== null}
        words={{
          none: form.channelIconNone,
          choose: form.channelIconChoose,
          change: form.channelIconChange,
          remove: form.channelIconRemove,
          missing: form.channelIconMissing,
        }}
      />
      <p
        data-scope="channel-icon"
        data-part="message"
        data-type="caption"
        role={errorCode === null ? "status" : "alert"}
        className="hub-has-scope hub-scope-channel-icon hub-has-part hub-part-message"
      >
        {saving !== null
          ? form.channelIconSaving
          : errorCode !== null
            ? form.channelIconSaveFailed(messages.scopedSpaces.errorMessage(errorCode))
            : null}
      </p>
    </section>
  );
}
