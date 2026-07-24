import { useEffect } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import {
  preferencesStore,
  usePreferencesStore,
} from "../../state/preferences/preferencesStore";
import type {
  AppMaterial,
  AppMotion,
  AppTheme,
  UiDensity,
} from "../../state/preferences/schema";

export function SettingsAppearanceSection() {
  const { messages } = useI18n();
  const committed = usePreferencesStore((state) => state.committed);
  const preview = usePreferencesStore((state) => state.preview);
  const hydration = usePreferencesStore((state) => state.hydration);
  const errorCode = usePreferencesStore((state) => state.errorCode);
  const effective = preview ?? committed;

  useEffect(
    () => () => {
      preferencesStore.getState().rollbackPreview();
    },
    [],
  );

  if (effective === null) return null;
  const previewActive = preview !== null;
  const themeOptions = [
    ["system", messages.settings.themeSystem],
    ["light", messages.settings.themeLight],
    ["dark", messages.settings.themeDark],
  ] as const;
  const materialOptions = [
    ["clear", messages.settings.materialClear],
    ["soft-glass", messages.settings.materialSoftGlass],
    ["reduced-transparency", messages.settings.materialReduced],
  ] as const;

  return (
    <section className="settings-section" aria-labelledby="settings-appearance-title">
      <header>
        <span className="settings-scope">{messages.settings.scopeDevice}</span>
        <h2 id="settings-appearance-title">
          {messages.settings.appearanceTitle}
        </h2>
        <p>{messages.settings.appearanceDescription}</p>
      </header>
      <div className="settings-control-list">
        <PreferenceSelect
          label={messages.settings.theme}
          value={effective.theme}
          disabled={hydration === "loading"}
          options={themeOptions}
          onChange={(theme) =>
            preferencesStore.getState().previewPatch({ theme: theme as AppTheme })
          }
        />
        <PreferenceSelect
          label={messages.settings.material}
          value={effective.material}
          disabled={hydration === "loading"}
          options={materialOptions}
          onChange={(material) =>
            preferencesStore
              .getState()
              .previewPatch({ material: material as AppMaterial })
          }
        />
        <PreferenceSelect
          label={messages.settings.motion}
          value={effective.motion}
          disabled={hydration === "loading"}
          options={[
            ["system", messages.settings.motionSystem],
            ["full", messages.settings.motionFull],
            ["reduced", messages.settings.motionReduced],
          ]}
          onChange={(motion) =>
            preferencesStore.getState().previewPatch({ motion: motion as AppMotion })
          }
        />
        <PreferenceSelect
          label={messages.settings.density}
          value={effective.density}
          disabled={hydration === "loading"}
          options={[
            ["comfortable", messages.settings.densityComfortable],
            ["compact", messages.settings.densityCompact],
          ]}
          onChange={(density) =>
            preferencesStore
              .getState()
              .previewPatch({ density: density as UiDensity })
          }
        />
      </div>
      <div className="settings-appearance-preview" aria-live="polite">
        <span>{previewActive ? messages.settings.previewActive : messages.settings.scopeDevice}</span>
        <strong>
          {themeOptions.find(([value]) => value === effective.theme)?.[1]} ·{" "}
          {materialOptions.find(([value]) => value === effective.material)?.[1]}
        </strong>
        <button type="button">{messages.settings.previewControl}</button>
      </div>
      {errorCode !== null && (
        <p className="settings-result settings-result-error" role="alert">
          {messages.settings.preferenceError}
        </p>
      )}
      <footer className="settings-section-actions">
        <HubButton
          type="button"
          variant="primary"
          disabled={!previewActive}
          onClick={() => void preferencesStore.getState().commitPreview()}
        >
          {messages.settings.keepChanges}
        </HubButton>
        <HubButton
          type="button"
          variant="quiet"
          disabled={!previewActive}
          onClick={() => preferencesStore.getState().rollbackPreview()}
        >
          {messages.settings.cancelPreview}
        </HubButton>
        <HubButton
          type="button"
          variant="quiet"
          onClick={() => void preferencesStore.getState().reset()}
        >
          {messages.settings.resetPreferences}
        </HubButton>
      </footer>
    </section>
  );
}

function PreferenceSelect({
  label,
  value,
  options,
  disabled,
  onChange,
}: {
  label: string;
  value: string;
  options: readonly (readonly [string, string])[];
  disabled: boolean;
  onChange(value: string): void;
}) {
  return (
    <label className="settings-control-row">
      <span>{label}</span>
      <select
        value={value}
        disabled={disabled}
        onChange={(event) => onChange(event.target.value)}
      >
        {options.map(([optionValue, optionLabel]) => (
          <option key={optionValue} value={optionValue}>
            {optionLabel}
          </option>
        ))}
      </select>
    </label>
  );
}
