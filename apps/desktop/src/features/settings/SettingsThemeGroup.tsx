import "./SettingsThemeGroup.css";
import { Download, Trash2, Upload } from "lucide-react";
import { useState, type CSSProperties } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import { appliedAppearanceStore } from "../../shared/theme/applyAppearance";
import { BUILT_IN_THEMES, type BuiltInThemeId } from "../../shared/theme/builtInThemes";
import { themeFileName, serializeTheme, THEME_MAX_BYTES, type ThemeError, type ThemeFile } from "../../shared/theme/themeData";
import { HubFileTrigger } from "../../shared/ui/primitive/HubFileTrigger";
import { HubTermTip } from "../../shared/ui/primitive/HubInfoTip";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { toast } from "../../shared/ui/overlay/toast";
import { lookLabel, useAppearance } from "../../shared/theme/useAppearance";
import {
  themeActions,
  themeLook,
  themeToExport,
  useThemeState,
  validateThemeText,
} from "../../state/appearance/themeStore";
import { SettingsGroup, SettingsResult, SettingsRow } from "./SettingsPage";
import { themeErrorText } from "./themeErrorText";

function presetPair(theme: ThemeFile): { ink: string; paper: string } {
  return {
    ink: theme.colours["--hub-bg-window"] ?? theme.colours["--hub-text-primary"] ?? "transparent",
    paper: theme.colours["--hub-text-primary"] ?? theme.colours["--hub-bg-window"] ?? "transparent",
  };
}

function download(theme: ThemeFile): void {
  const blob = new Blob([serializeTheme(theme)], { type: "application/json" });
  const url = URL.createObjectURL(blob);
  const anchor = document.createElement("a");
  anchor.href = url;
  anchor.download = themeFileName(theme);
  anchor.rel = "noopener";
  document.body.append(anchor);
  anchor.click();
  anchor.remove();
  window.setTimeout(() => URL.revokeObjectURL(url), 1_000);
}

export function SettingsThemeGroup({ beforePreview }: { beforePreview?: () => Promise<void> }) {
  const { messages } = useI18n();
  const text = messages.appearance;
  const theme = text.theme;
  const confirm = useConfirm();
  const installed = useThemeState((state) => state.installed);
  const preview = useThemeState((state) => state.preview);
  const saveFailed = useThemeState((state) => state.saveFailed);
  const look = useAppearance().effective.look;
  const [error, setError] = useState<ThemeError | null>(null);
  const [failure, setFailure] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const active = preview ?? installed;
  const activeLook = active === null ? null : lookLabel(text, themeLook(active));
  const installedLook = installed === null ? null : lookLabel(text, themeLook(installed));

  async function importFile(file: File): Promise<void> {
    setError(null);
    setFailure(null);
    if (file.size > THEME_MAX_BYTES) {
      setError({ code: "size" });
      return;
    }
    setBusy(true);
    try {
      const result = await validateThemeText(await file.text());
      if (!result.ok) {
        setError(result.error);
        return;
      }
      try {
        await beforePreview?.();
      } catch {
        setFailure(theme.previewFailed);
        return;
      }
      themeActions.preview(result.theme);
    } catch {
      setFailure(theme.previewFailed);
    } finally {
      setBusy(false);
    }
  }

  async function exportTheme(): Promise<void> {
    setFailure(null);
    try {
      const current = appliedAppearanceStore.getState().effective.look;
      const themeToSave = await themeToExport(current, lookLabel(text, current), theme.authorYappers);
      download(themeToSave);
      toast.show({ tone: "positive", title: theme.exportedToast, owner: "settings-theme" });
    } catch {
      toast.show({ tone: "danger", title: theme.exportFailed, owner: "settings-theme" });
    }
  }

  async function removeTheme(): Promise<void> {
    const answer = await confirm({
      title: theme.removeTitle,
      description: theme.removeBody,
      confirmLabel: theme.removeAction,
      tone: "danger",
    });
    if (answer.status !== "confirmed") return;
    const saved = themeActions.remove();
    if (!saved) toast.show({ tone: "warning", title: theme.saveFailed, owner: "settings-theme" });
    else toast.show({ tone: "positive", title: theme.removedToast, owner: "settings-theme" });
  }

  async function previewPreset(themeFile: ThemeFile): Promise<void> {
    setError(null);
    setFailure(null);
    try {
      await beforePreview?.();
    } catch {
      setFailure(theme.previewFailed);
      return;
    }
    themeActions.preview(themeFile);
  }

  return (
    <SettingsGroup
      className="settings-theme-group"
      title={theme.title}
      info={<HubTermTip term="theme" />}
      description={theme.description}
    >
      <SettingsRow wide label={theme.installed}>
        <div className="settings-theme-installed">
          {active === null ? (
            <p className="settings-theme-meta">{theme.none}</p>
          ) : (
            <div className="settings-theme-detail">
              <span className="settings-theme-name">{active.name}</span>
              <span className="settings-theme-meta">
                {theme.by(active.author)} · {theme.layout(activeLook ?? "")}
              </span>
              {preview !== null && <span className="settings-theme-meta">{theme.previewing(preview.name)}</span>}
              {preview === null && installed !== null && look !== themeLook(installed) && (
                <span className="settings-theme-meta">{theme.inactive(installedLook ?? "")}</span>
              )}
            </div>
          )}
          <div className="settings-theme-actions">
            <HubButton type="button" size="sm" variant="secondary" icon={<Download aria-hidden="true" size={15} />}
              onClick={() => void exportTheme()}>
              {theme.export}
            </HubButton>
            {installed !== null && preview === null && (
              <HubButton type="button" size="sm" variant="quiet" icon={<Trash2 aria-hidden="true" size={15} />}
                onClick={() => void removeTheme()}>
                {theme.remove}
              </HubButton>
            )}
          </div>
        </div>
      </SettingsRow>

      <SettingsRow wide label={theme.import} description={theme.importHint}>
        <div className="settings-theme-import">
          <HubFileTrigger
            label={theme.chooseFile}
            icon={<Upload aria-hidden="true" size={15} />}
            size="sm"
            accept=".json,application/json"
            disabled={busy}
            busy={busy}
            onFiles={(files) => {
              const file = files[0];
              if (file !== undefined) void importFile(file);
            }}
          />
          {error !== null && <SettingsResult tone="error">{themeErrorText(theme.errors, error)}</SettingsResult>}
          {failure !== null && <SettingsResult tone="error">{failure}</SettingsResult>}
          {saveFailed && <SettingsResult tone="error">{theme.saveFailed}</SettingsResult>}
        </div>
      </SettingsRow>

      <SettingsRow wide label={theme.builtIn} description={theme.builtInHint}>
        <div className="settings-theme-presets" role="group" aria-label={theme.builtIn}>
          {BUILT_IN_THEMES.map(({ id, theme: preset }) => {
            const selected = active !== null && active.name === preset.name &&
              active.author === preset.author && active.base === preset.base && active.scheme === preset.scheme;
            const pair = presetPair(preset);
            return (
              <HubButton key={id} type="button" size="sm"
                variant={selected ? "primary" : "secondary"} pressed={selected}
                onClick={() => void previewPreset(preset)}>
                <span className="settings-theme-swatch" aria-hidden="true"
                  style={{ "--theme-ink": pair.ink, "--theme-paper": pair.paper } as CSSProperties} />
                {theme.presetNames[id as BuiltInThemeId]}
              </HubButton>
            );
          })}
        </div>
      </SettingsRow>
    </SettingsGroup>
  );
}
