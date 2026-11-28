import { useEffect, useState } from "react";

import { commandErrorCode } from "../../bridge/commandErrors";
import { getPokeSettings, setPokeReceive } from "../../bridge/dmPokeBridge";
import { parseAppSnapshot } from "../../bridge/snapshotDto";
import { useI18n } from "../../i18n/I18nProvider";
import { canonicalStore } from "../../state/canonical/canonicalStore";
import { HubSwitch } from "../../shared/ui/primitive/HubSwitch";
import { SettingsGroup, SettingsResult } from "./SettingsPage";

/**
 * "Receive pokes": an easter-egg nudge friends may send while both are online.
 * Off by default, and the choice is published in the signed profile so the
 * friend's card carries it without any extra fetch.
 */
export function SettingsPokesGroup() {
  const { messages } = useI18n();
  const text = messages.settings.pokes;
  const [checked, setChecked] = useState(false);
  const [loaded, setLoaded] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    let live = true;
    void getPokeSettings()
      .then((settings) => {
        if (live) setChecked(settings.receivePokes);
      })
      .catch(() => undefined)
      .finally(() => {
        if (live) setLoaded(true);
      });
    return () => {
      live = false;
    };
  }, []);
  return (
    <>
      <SettingsGroup title={text.title} description={text.description}>
        <HubSwitch
          checked={checked}
          busy={busy}
          disabled={!loaded}
          label={text.toggle}
          description={text.toggleDescription}
          onCheckedChange={(next) => {            if (busy) return;
            setBusy(true);
            setError(null);
            const previous = checked;
            setChecked(next);
            void setPokeReceive(next)
              .then((snapshot) => {
                if (!canonicalStore.getState().acceptSnapshot(parseAppSnapshot(snapshot))) {
                  setChecked(previous);
                }
              })
              .catch((reason) => {
                setChecked(previous);
                setError(commandErrorCode(reason));
              })
              .finally(() => setBusy(false));
          }}
        />
        {!checked && (
          <p data-type="caption" data-settings-note="poke-self-off">
            {text.selfOffHint}
          </p>
        )}
      </SettingsGroup>
      {error !== null && (
        <SettingsResult tone="error">
          <strong>{text.failedTitle}</strong> {text.failed}
        </SettingsResult>
      )}
    </>
  );
}
