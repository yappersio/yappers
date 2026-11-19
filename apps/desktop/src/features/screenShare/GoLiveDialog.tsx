import { Lock, Users } from "lucide-react";
import { useEffect, useMemo, useState } from "react";

import {
  getScreenShareSettings,
  openScreenRecordingSettings,
  type ShareQuality,
} from "../../bridge/screenShareBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { HubFormDialog, type FormSubmitResult } from "../../shared/ui/overlay/HubFormDialog";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubChoiceCards } from "../../shared/ui/primitive/HubChoiceCards";
import { HubInfoTip } from "../../shared/ui/primitive/HubInfoTip";
import { HubSwitch } from "../../shared/ui/primitive/HubSwitch";

import type { PresetCapability, ScreenShareCapabilities } from "./capabilityProbe";
import {
  bestForForFrameRate,
  initialChoice,
  offeredPresets,
  presetFor,
  readGoLiveChoice,
  withHostEstimates,
  writeGoLiveChoice,
} from "./goLiveModel";
import { QualityFields } from "./QualityFields";
import { shareFailureText } from "./screenShareNotices";
import { screenPublisher } from "./publishers";
import type { BestFor, ShareSurface } from "./shareController";
import { accountStorage } from "../../shared/storage/scopedStorage";

/** A picture of what is shared, drawn in the look's own tokens (`currentColor` and its fills). */
function SurfaceArt({ surface }: { surface: ShareSurface }) {
  return (
    <svg
      data-scope="go-live"
      data-part="art"
      data-surface={surface}
      viewBox="0 0 160 90"
      focusable="false"
      aria-hidden="true"
      className="hub-has-scope hub-scope-go-live hub-has-part hub-part-art"
    >
      {surface === "monitor" ? (
        <>
          <rect data-part="frame" x="24" y="10" width="112" height="62" rx="5"
            className="hub-has-part hub-part-frame"
          />
          <rect data-part="display" x="30" y="16" width="100" height="50" rx="2"
            className="hub-has-part hub-part-display"
          />
          <rect data-part="ink" x="36" y="22" width="34" height="5" rx="1.5"
            className="hub-has-part hub-part-ink"
          />
          <rect data-part="ink" x="36" y="31" width="54" height="4" rx="1.5"
            className="hub-has-part hub-part-ink"
          />
          <rect data-part="ink" x="36" y="39" width="46" height="4" rx="1.5"
            className="hub-has-part hub-part-ink"
          />
          <rect data-part="accent" x="96" y="22" width="28" height="38" rx="2"
            className="hub-has-part hub-part-accent"
          />
          <path data-part="stand" d="M80 72v8M62 80h36"
            className="hub-has-part hub-part-stand"
          />
        </>
      ) : (
        <>
          <rect data-part="backdrop" x="22" y="12" width="116" height="66" rx="5"
            className="hub-has-part hub-part-backdrop"
          />
          <rect data-part="frame" x="40" y="20" width="96" height="58" rx="5"
            className="hub-has-part hub-part-frame"
          />
          <path data-part="bar" d="M40 33h96"
            className="hub-has-part hub-part-bar"
          />
          <circle data-part="dot" cx="48" cy="26.5" r="2"
            className="hub-has-part hub-part-dot"
          />
          <circle data-part="dot" cx="56" cy="26.5" r="2"
            className="hub-has-part hub-part-dot"
          />
          <circle data-part="dot" cx="64" cy="26.5" r="2"
            className="hub-has-part hub-part-dot"
          />
          <rect data-part="ink" x="48" y="41" width="40" height="5" rx="1.5"
            className="hub-has-part hub-part-ink"
          />
          <rect data-part="ink" x="48" y="50" width="70" height="4" rx="1.5"
            className="hub-has-part hub-part-ink"
          />
          <rect data-part="ink" x="48" y="58" width="56" height="4" rx="1.5"
            className="hub-has-part hub-part-ink"
          />
        </>
      )}
    </svg>
  );
}

export interface GoLiveChoiceState {
  surface: ShareSurface;
  /** `null` when this device offers no quality at all. */
  quality: ShareQuality | null;
  bestFor: BestFor;
  /** "Include sound": counts only where the host can capture the system's sound. */
  sound: boolean;
}

export interface GoLiveDialogViewProps {
  open: boolean;
  /** `false`: rendered in place, not modal (galleries and markup tests). */
  portal?: boolean;
  /** Who the stream goes to, in a sentence. */
  description: string;
  choice: GoLiveChoiceState;
  offered: readonly PresetCapability[];
  privacyMode: boolean;
  /** The host captures the system's sound: "Include sound" is offered. */
  soundAvailable: boolean;
  /** `false` where the host cannot take "Best for" yet (the native screen capture). */
  /** What this device can share is still being read. */
  loading: boolean;
  /** Going live is under way: the source picker is open. */
  working: boolean;
  /** macOS refused the capture: where to allow it shows, with a way there. */
  denied?: boolean;
  onOpenSettings?(): void;
  onChange(choice: GoLiveChoiceState): void;
  onSubmit(): FormSubmitResult | Promise<FormSubmitResult>;
  onClose(): void;
}

/**
 * The Go Live modal (T13, SS6; `docs/design/screen-share.md`, "What the user gets"),
 * presentational: what to share as two large cards, Screen or Window; the resolution and the
 * frame rate; how many viewers this device's upload feeds directly at that choice (and, in
 * privacy mode, that fewer are fed and why only 720p and 1080p are there); "Include sound" where
 * the host captures the system's sound (Windows, SS7), everything but Hub's own; who can watch;
 * and Go live, which opens the platform's picker with the chosen kind preselected.
 */
export function GoLiveDialogView({
  open,
  portal,
  description,
  choice,
  offered,
  privacyMode,
  soundAvailable,
  loading,
  working,
  denied = false,
  onOpenSettings,
  onChange,
  onSubmit,
  onClose,
}: GoLiveDialogViewProps) {
  const { messages } = useI18n();
  const text = messages.screenShare;
  const preset = choice.quality === null ? undefined : presetFor(offered, choice.quality);
  const ready = !loading && choice.quality !== null;
  return (
    <HubFormDialog
      open={open}
      portal={portal}
      size="lg"
      title={text.goLiveTitle}
      description={description}
      submitLabel={text.goLive}
      submitDisabled={!ready}
      onClose={onClose}
      onSubmit={onSubmit}
      contentProps={{ "data-dialog": "go-live" }}
      feedback={
        working ? (
          <p data-scope="go-live" data-part="working"
            className="hub-has-scope hub-scope-go-live hub-has-part hub-part-working"
          >
            {text.goLiveWorking}
          </p>
        ) : denied ? (
          <div data-scope="go-live" data-part="denied" role="alert" className="hub-has-scope hub-scope-go-live hub-has-part hub-part-denied">
            <p data-scope="go-live" data-part="denied-text" className="hub-has-scope hub-scope-go-live hub-has-part hub-part-denied-text">
              {text.captureDenied}
            </p>
            <HubButton type="button" variant="secondary" size="sm" onClick={onOpenSettings}>
              {text.openSettings}
            </HubButton>
          </div>
        ) : null
      }
    >
      <div data-scope="go-live" data-part="body"
        className="hub-has-scope hub-scope-go-live hub-has-part hub-part-body"
      >
        <HubChoiceCards
          legend={text.whatToShare}
          debounceMs={0}
          disabled={working}
          value={choice.surface}
          onValueChange={(value) => onChange({ ...choice, surface: value as ShareSurface })}
          options={[
            {
              value: "monitor",
              label: text.screen,
              description: text.screenDescription,
              preview: <SurfaceArt surface="monitor" />,
            },
            {
              value: "window",
              label: text.window,
              description: text.windowDescription,
              preview: <SurfaceArt surface="window" />,
            },
          ]}
        />
        {choice.surface === "window" && (
          <div data-scope="go-live" data-part="window-tip"
            className="hub-has-scope hub-scope-go-live hub-has-part hub-part-window-tip"
          >
            <span data-scope="go-live" data-part="window-tip-label"
              className="hub-has-scope hub-scope-go-live hub-has-part hub-part-window-tip-label"
            >
              {text.windowTipLead}
            </span>
            <HubInfoTip label={text.windowTipLabel}>{text.windowTip}</HubInfoTip>
          </div>
        )}
        {loading ? (
          <p data-scope="go-live" data-part="loading" role="status"
            className="hub-has-scope hub-scope-go-live hub-has-part hub-part-loading"
          >
            {text.loadingSettings}
          </p>
        ) : choice.quality === null ? (
          <p data-scope="go-live" data-part="empty" role="alert"
            className="hub-has-scope hub-scope-go-live hub-has-part hub-part-empty"
          >
            {text.noQualityOffered}
          </p>
        ) : (
          <>
            <QualityFields
              offered={offered}
              quality={choice.quality}
              bestFor={choice.bestFor}
              disabled={working}
              onChange={(quality) => {
                const bestFor = bestForForFrameRate(quality.frameRate, choice.bestFor);
                onChange({ ...choice, quality: { ...quality, bestFor }, bestFor });
              }}
              onBestForChange={(bestFor) =>
                onChange({
                  ...choice,
                  quality: choice.quality === null ? null : { ...choice.quality, bestFor },
                  bestFor,
                })
              }
            />
            <div data-scope="go-live" data-part="estimate" data-privacy={privacyMode || undefined}
              className="hub-has-scope hub-scope-go-live hub-has-part hub-part-estimate"
            >
              <Users size={16} aria-hidden="true" />
              <div data-scope="go-live" data-part="estimate-text"
                className="hub-has-scope hub-scope-go-live hub-has-part hub-part-estimate-text"
              >
                <p data-scope="go-live" data-part="direct"
                  className="hub-has-scope hub-scope-go-live hub-has-part hub-part-direct"
                >
                  {preset === undefined || preset.directViewers === 0
                    ? text.directViewersNone
                    : text.directViewers(preset.directViewers)}
                  {preset !== undefined && preset.directViewers > 0 && (
                    <> {text.directViewersMore}</>
                  )}
                </p>
                {privacyMode && (
                  <p data-scope="go-live" data-part="privacy"
                    className="hub-has-scope hub-scope-go-live hub-has-part hub-part-privacy"
                  >
                    <b>{text.privacyMode}.</b> {text.privacyModeHint}
                  </p>
                )}
              </div>
            </div>
          </>
        )}
        {soundAvailable && (
          <div data-scope="go-live" data-part="sound"
            className="hub-has-scope hub-scope-go-live hub-has-part hub-part-sound"
          >
            <HubSwitch
              checked={choice.sound}
              disabled={working}
              label={text.includeSound}
              description={text.includeSoundHint}
              onCheckedChange={(sound) => onChange({ ...choice, sound })}
            />
          </div>
        )}
        <p data-scope="go-live" data-part="note"
          className="hub-has-scope hub-scope-go-live hub-has-part hub-part-note"
        >
          <Lock size={13} aria-hidden="true" />
          {text.onlyThisCall} {text.pickerNext(choice.surface)}
        </p>
      </div>
    </HubFormDialog>
  );
}

interface HostView {
  capabilities: ScreenShareCapabilities;
  privacyMode: boolean;
  /** The host captures the system's sound. */
  streamAudio: boolean;
}

/**
 * The Go Live modal on the real app: it asks the host what it offers each time it opens (privacy
 * mode and the estimate change), starts at the last choice made on this device, and on Go live
 * hands the choice to the share controller. The picker being cancelled is nothing: the modal stays.
 */
export function GoLiveDialog({
  open,
  onClose,
  description,
  capabilities,
}: {
  open: boolean;
  onClose(): void;
  description: string;
  capabilities: ScreenShareCapabilities;
}) {
  const { messages } = useI18n();
  const text = messages.screenShare;
  const [host, setHost] = useState<HostView | null>(null);
  const [choice, setChoice] = useState<GoLiveChoiceState>({
    surface: "monitor",
    quality: null,
    bestFor: "motion",
    sound: true,
  });
  const [working, setWorking] = useState(false);
  const [denied, setDenied] = useState(false);

  useEffect(() => {
    if (!open) return;
    let current = true;
    setHost(null);
    setDenied(false);
    const settle = (view: HostView) => {
      if (!current) return;
      const offered = offeredPresets(view.capabilities, view.privacyMode);
      setHost(view);
      setChoice(initialChoice(readGoLiveChoice(accountStorage), offered, view.privacyMode));
    };
    getScreenShareSettings().then(
      (settings) =>
        settle({
          capabilities: withHostEstimates(capabilities, settings),
          privacyMode: settings.privacyMode,
          streamAudio: settings.streamAudio,
        }),
      () => settle({ capabilities, privacyMode: false, streamAudio: false }),
    );
    return () => {
      current = false;
    };
  }, [open, capabilities]);

  const offered = useMemo(
    () => (host === null ? [] : offeredPresets(host.capabilities, host.privacyMode)),
    [host],
  );

  async function submit(): Promise<FormSubmitResult> {
    if (host === null || choice.quality === null) {
      return { ok: false, message: text.noQualityOffered };
    }
    const quality = choice.quality;
    writeGoLiveChoice(accountStorage, {
      surface: choice.surface,
      quality,
      bestFor: choice.bestFor,
      sound: choice.sound,
    });
    setWorking(true);
    setDenied(false);
    try {
      const result = await screenPublisher.start({
        surface: choice.surface,
        quality,
        bestFor: choice.bestFor,
        capabilities: host.capabilities,
        soundAvailable: host.streamAudio,
        sound: host.streamAudio && choice.sound,
      });
      if (result.ok || result.reason === "busy") {
        onClose();
        return { ok: true };
      }
      if (result.reason === "capture_denied") {
        setDenied(true);
        return undefined;
      }
      const message = shareFailureText(text, result);
      return message === null ? undefined : { ok: false, message };
    } finally {
      setWorking(false);
    }
  }

  return (
    <GoLiveDialogView
      open={open}
      description={description}
      choice={choice}
      offered={offered}
      privacyMode={host?.privacyMode ?? false}
      soundAvailable={host?.streamAudio ?? false}
      loading={host === null}
      working={working}
      denied={denied}
      onOpenSettings={() => void openScreenRecordingSettings().catch(() => undefined)}
      onChange={setChoice}
      onSubmit={submit}
      onClose={onClose}
    />
  );
}
