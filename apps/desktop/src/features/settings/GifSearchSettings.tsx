import { useEffect, useState } from "react";

import { openExternalUrl } from "../../bridge/linkOpenerBridge";
import { useI18n } from "../../i18n/I18nProvider";
import type { GifProvider } from "../expressions/gifProvider";
import {
  DEFAULT_GIF_PROVIDER_ID,
  GIF_PROVIDERS,
  gifProviderById,
} from "../expressions/gifProviderRegistry";
import { useGifKeyPresence } from "../expressions/gifKeyPresenceStore";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubField } from "../../shared/ui/primitive/HubField";
import { HubRadioGroup } from "../../shared/ui/primitive/HubRadioGroup";
import { HubSecretField } from "../../shared/ui/primitive/HubSecretField";
import { SettingsGroup, SettingsResult, SettingsRow, type SettingsResultTone } from "./SettingsPage";

const GIPHY_KEYS_URL = "https://developers.giphy.com/";

interface Result {
  tone: SettingsResultTone;
  text: string;
}

export interface GifSearchSettingsViewProps {
  providers: readonly GifProvider[];
  providerId: string;
  /** Whether this account has a saved key for the selected provider. */
  present: boolean;
  busy: "test" | "remove" | null;
  draft: string;
  result: Result | null;
  onProviderChange(providerId: string): void;
  onDraftChange(value: string): void;
  onTest(): void;
  onRemove(): void;
}

/** Settings > Chat's GIF search group, as it draws one state. */
export function GifSearchSettingsView({
  providers,
  providerId,
  present,
  busy,
  draft,
  result,
  onProviderChange,
  onDraftChange,
  onTest,
  onRemove,
}: GifSearchSettingsViewProps) {
  const { messages } = useI18n();
  const text = messages.expressions.settings;
  return (
    <SettingsGroup title={text.title} description={text.description}>
      <SettingsRow label={text.provider} wide>
        <HubRadioGroup
          legend={text.provider}
          orientation="horizontal"
          value={providerId}
          onValueChange={onProviderChange}
          options={providers.map((provider) => ({
            value: provider.id,
            label: provider.name,
          }))}
        />
      </SettingsRow>
      <SettingsRow label={text.apiKey} description={text.apiKeyDescription} wide>
        <div className="gif-search-controls">
          <HubField label={text.apiKey} labelHidden messageLines={1}>
            <HubSecretField
              value={draft}
              onChange={(event) => onDraftChange(event.target.value)}
              revealLabel={text.reveal}
              autoComplete="off"
              spellCheck={false}
              placeholder={present ? text.savedPlaceholder : text.apiKeyPlaceholder}
              disabled={busy !== null}
            />
          </HubField>
          <HubButton
            type="button"
            variant="primary"
            state={busy === "test" ? "busy" : "idle"}
            disabled={busy !== null || draft.trim() === ""}
            onClick={onTest}
          >
            {busy === "test" ? text.testing : text.test}
          </HubButton>
          {present && (
            <HubButton
              type="button"
              variant="secondary"
              state={busy === "remove" ? "busy" : "idle"}
              disabled={busy !== null}
              onClick={onRemove}
            >
              {busy === "remove" ? text.removing : text.remove}
            </HubButton>
          )}
        </div>
      </SettingsRow>
      {result !== null && (
        <SettingsResult tone={result.tone}>{result.text}</SettingsResult>
      )}
      <p className="gif-search-help" data-type="caption">
        {text.help}{" "}
        <HubButton
          type="button"
          variant="link"
          size="sm"
          onClick={() => void openExternalUrl(GIPHY_KEYS_URL).catch(() => undefined)}
        >
          developers.giphy.com
        </HubButton>
      </p>
      <p className="gif-search-privacy" data-type="caption">{text.privacy}</p>
    </SettingsGroup>
  );
}

/**
 * The user's own GIPHY key (Settings > Chat). The key is tested with one
 * search call and saved only when it works; after that the field never shows
 * it again. Removing it hides the picker's GIF tab at once.
 */
export function GifSearchSettings() {
  const { messages } = useI18n();
  const text = messages.expressions.settings;
  const [providerId, setProviderId] = useState(DEFAULT_GIF_PROVIDER_ID);
  const provider = gifProviderById(providerId);
  const present = useGifKeyPresence((state) => state.present[providerId] === true);
  const refresh = useGifKeyPresence((state) => state.refresh);
  const testAndSave = useGifKeyPresence((state) => state.testAndSave);
  const removeKey = useGifKeyPresence((state) => state.remove);
  const [draft, setDraft] = useState("");
  const [busy, setBusy] = useState<"test" | "remove" | null>(null);
  const [result, setResult] = useState<Result | null>(null);

  useEffect(() => {
    void refresh(providerId);
  }, [providerId, refresh]);

  const chooseProvider = (next: string) => {
    if (gifProviderById(next) === null) return;
    setProviderId(next);
    setDraft("");
    setResult(null);
  };

  const test = async () => {
    if (draft.trim() === "" || busy !== null) return;
    setBusy("test");
    setResult(null);
    try {
      const outcome = await testAndSave(providerId, draft);
      setResult({
        tone: outcome === "ok" ? "success"
          : outcome === "invalid" ? "error"
          : "warning",
        text: outcome === "ok" ? text.saved
          : outcome === "invalid" ? text.testInvalid
          : outcome === "rateLimited" ? text.testRateLimited
          : outcome === "offline" ? text.testOffline
          : text.testUnavailable,
      });
      if (outcome === "ok") setDraft("");
    } catch {
      setResult({ tone: "error", text: text.saveFailed });
    } finally {
      setBusy(null);
    }
  };

  const remove = async () => {
    if (busy !== null) return;
    setBusy("remove");
    setResult(null);
    try {
      await removeKey(providerId);
      setResult({ tone: "success", text: text.removed });
    } catch {
      setResult({ tone: "error", text: text.removeFailed });
    } finally {
      setBusy(null);
    }
  };

  return (
    <GifSearchSettingsView
      providers={GIF_PROVIDERS}
      providerId={provider?.id ?? providerId}
      present={present}
      busy={busy}
      draft={draft}
      result={result}
      onProviderChange={chooseProvider}
      onDraftChange={setDraft}
      onTest={() => void test()}
      onRemove={() => void remove()}
    />
  );
}
