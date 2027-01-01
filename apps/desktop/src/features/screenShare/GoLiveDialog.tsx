import { Lock, Users } from "lucide-react";
import { useEffect, useMemo, useState } from "react";

import {
  getScreenShareSettings,
  openScreenRecordingSettings,
  type ScreenSharePicker,
  type ShareQuality,
} from "../../bridge/screenShareBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { HubFormDialog, type FormSubmitResult } from "../../shared/ui/overlay/HubFormDialog";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubChoiceCards } from "../../shared/ui/primitive/HubChoiceCards";
import { HubInfoTip } from "../../shared/ui/primitive/HubInfoTip";
import { HubSelect } from "../../shared/ui/overlay/HubSelect";
import { canOpenAppSettings, openAppSettings } from "../../shared/platform/appSettings";
import {
  cameraChoiceStore,
  namesHidden,
  useVideoInputs,
  videoInputName,
  videoInputStore,
  type VideoInput,
} from "../calls/videoDevices";
import { HubSwitch } from "../../shared/ui/primitive/HubSwitch";

import type { PresetCapability, ScreenShareCapabilities } from "./capabilityProbe";
import {
  bestForForFrameRate,
  deviceToStream,
  initialChoice,
  nearestQuality,
  offeredPresets,
  offersVideoDevice,
  presetFor,
  readGoLiveChoice,
  withHostEstimates,
  writeGoLiveChoice,
} from "./goLiveModel";
import { NativeSourceList } from "./NativeSourceList";
import { QualityFields } from "./QualityFields";
import { shareFailureText } from "./screenShareNotices";
import { screenPublisher } from "./publishers";
import type {
  BestFor,
  ShareController,
  ShareResult,
  ShareSurface,
  StartRequest,
} from "./shareController";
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
      {surface === "device" ? (
        <>
          <rect data-part="backdrop" x="22" y="12" width="116" height="66" rx="5"
            className="hub-has-part hub-part-backdrop"
          />
          <rect data-part="frame" x="44" y="28" width="58" height="36" rx="6"
            className="hub-has-part hub-part-frame"
          />
          <path data-part="bar" d="M102 40l16-9v30l-16-9z"
            className="hub-has-part hub-part-bar"
          />
          <circle data-part="dot" cx="54" cy="37" r="3"
            className="hub-has-part hub-part-dot"
          />
          <rect data-part="ink" x="52" y="48" width="30" height="5" rx="1.5"
            className="hub-has-part hub-part-ink"
          />
          <rect data-part="accent" x="52" y="56" width="18" height="4" rx="1.5"
            className="hub-has-part hub-part-accent"
          />
        </>
      ) : surface === "monitor" ? (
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
  /** The video device a `device` surface streams; `null` when none is listed. */
  deviceId: string | null;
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
  /** This device streams a video device: the third card is offered. */
  offersDevice?: boolean;
  /** This device captures its screen: Screen and Window are offered (not on Linux's WebKitGTK). */
  offersScreen?: boolean;
  /** The video devices to choose from; `null` while they are listed. */
  devices?: readonly VideoInput[] | null;
  /** The device list opened: names may need the camera allowed first. */
  onDevicesOpen?(): void;
  /**
   * The app's own picker (Windows native capture): it lists the sources, so the Screen or Window
   * cards stay and Go live needs one listed source chosen. Without it the system picker chooses
   * the source, and the dialog asks for no kind: the picker offers screen and window itself.
   */
  ownPicker?: { value: string | null; onChange(id: string | null): void };
  /**
   * The app asks Screen or Window and the system's picker then lists that kind (macOS' native
   * capture): the cards stay, with no source list.
   */
  picksKind?: boolean;
  /** What this device can share is still being read. */
  loading: boolean;
  /** Going live is under way: the source picker is open. */
  working: boolean;
  /** The system refused the capture (screen recording, or the camera): where to allow it shows. */
  denied?: boolean;
  onOpenSettings?(): void;
  onChange(choice: GoLiveChoiceState): void;
  onSubmit(): FormSubmitResult | Promise<FormSubmitResult>;
  onClose(): void;
}

/**
 * The Go Live modal (T13, SS6; `docs/design/screen-share.md`, "What the user gets"),
 * presentational: the resolution and the frame rate; how many viewers this device's upload feeds
 * directly at that choice (and, in privacy mode, that fewer are fed and why only 720p and 1080p
 * are there); "Include sound" where the host captures the system's sound (Windows, SS7),
 * everything but Hub's own; who can watch; and Go live. The source is asked for once: the
 * Screen/Window cards appear where the app asks the kind (the app's own picker, with its source
 * list, or macOS' per-kind picker), while the system picker's path offers one "Screen or window"
 * card and says it will ask which next.
 */
export function GoLiveDialogView({
  open,
  portal,
  description,
  choice,
  offered,
  privacyMode,
  soundAvailable,
  offersDevice = false,
  offersScreen = true,
  devices = null,
  onDevicesOpen,
  ownPicker,
  picksKind = false,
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
  // The system picker asks for the source itself: a display starts at the screen (its default
  // tab), and the Screen and Window cards would only ask the same question twice, so one "Screen
  // or window" card stands for it. The cards stay where the app asks the kind: its own picker
  // lists one kind of source at a time, and macOS' picker opens for one kind.
  const systemPicker = ownPicker === undefined && !picksKind;
  const surface: ShareSurface =
    systemPicker && choice.surface !== "device" ? "monitor" : choice.surface;
  const device = surface === "device";
  const listing = ownPicker !== undefined && offersScreen && !device;
  const ready =
    !loading &&
    choice.quality !== null &&
    (!device || choice.deviceId !== null) &&
    (!listing || ownPicker.value !== null);
  const surfaces = [
    ...(systemPicker && offersScreen && offersDevice
      ? [
        {
          value: "monitor",
          label: text.screenOrWindow,
          description: text.screenOrWindowDescription,
          preview: <SurfaceArt surface="monitor" />,
        },
      ]
      : []),
    ...(!systemPicker && offersScreen
      ? [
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
      ]
      : []),
    ...(offersDevice
      ? [
        {
          value: "device",
          label: text.videoDevice,
          description: text.videoDeviceDescription,
          preview: <SurfaceArt surface="device" />,
        },
      ]
      : []),
  ];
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
              {device ? text.deviceDenied : text.captureDenied}
            </p>
            {onOpenSettings !== undefined && (
              <HubButton type="button" variant="secondary" size="sm" onClick={onOpenSettings}>
                {text.openSettings}
              </HubButton>
            )}
          </div>
        ) : null
      }
    >
      <div data-scope="go-live" data-part="body"
        className="hub-has-scope hub-scope-go-live hub-has-part hub-part-body"
      >
        {surfaces.length > 0 && (
          <HubChoiceCards
            legend={text.whatToShare}
            debounceMs={0}
            disabled={working}
            value={surface}
            onValueChange={(value) => onChange({ ...choice, surface: value as ShareSurface })}
            options={surfaces}
          />
        )}
        {listing && (
          <NativeSourceList
            surface={surface === "window" ? "window" : "monitor"}
            active={open && !loading}
            value={ownPicker.value}
            disabled={working}
            onChange={ownPicker.onChange}
          />
        )}
        {!systemPicker && surface === "window" && (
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
        {device && (
          <div data-scope="go-live" data-part="device"
            className="hub-has-scope hub-scope-go-live hub-has-part hub-part-device"
          >
            <div data-scope="go-live" data-part="device-tip"
              className="hub-has-scope hub-scope-go-live hub-has-part hub-part-device-tip"
            >
              <span data-scope="go-live" data-part="device-tip-label"
                className="hub-has-scope hub-scope-go-live hub-has-part hub-part-device-tip-label"
              >
                {text.videoDeviceTipLead}
              </span>
              <HubInfoTip label={text.videoDeviceTipLabel}>{text.videoDeviceTip}</HubInfoTip>
            </div>
            <HubSelect
              label={text.deviceLabel}
              labelVisibility="hidden"
              value={choice.deviceId}
              options={(devices ?? []).map((input, index) => ({
                value: input.deviceId,
                label: videoInputName(input, index, text.deviceUnnamed),
              }))}
              placeholder={text.noVideoDevice}
              emptyLabel={text.noVideoDevice}
              size="sm"
              width="match"
              loading={devices === null}
              loadingLabel={text.loadingSettings}
              disabled={working}
              onOpenChange={(open) => {
                if (open) onDevicesOpen?.();
              }}
              onValueChange={(deviceId) => onChange({ ...choice, deviceId })}
            />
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
          {text.onlyThisCall}
          {listing ? null : device ? (
            <> {text.pickerNextDevice}</>
          ) : systemPicker ? (
            <> {text.pickerNextSystem}</>
          ) : picksKind ? (
            <> {surface === "window" ? text.pickerNextWindow : text.pickerNextScreen}</>
          ) : null}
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
  /** Who chooses the source (`ScreenSharePicker`). */
  picker: ScreenSharePicker;
}

type GoLiveHost = Pick<HostView, "capabilities" | "picker" | "streamAudio">;

/**
 * The one start Go live asks for. A display on the system picker's path starts at the screen (the
 * picker then offers screen and window itself), where the app asks the kind the chosen kind goes
 * in, and only the app's own picker carries a source id. `null` when this device offers no
 * quality at all.
 */
export function goLiveStartRequest(
  choice: GoLiveChoiceState,
  host: GoLiveHost,
  deviceId: string | null,
  sourceId: string | null,
): StartRequest | null {
  if (choice.quality === null) return null;
  const device = choice.surface === "device";
  return {
    surface: !device && host.picker === "system" ? "monitor" : choice.surface,
    ...(device && deviceId !== null ? { deviceId } : {}),
    ...(!device && host.picker === "list" && sourceId !== null ? { sourceId } : {}),
    quality: choice.quality,
    bestFor: choice.bestFor,
    capabilities: host.capabilities,
    soundAvailable: host.streamAudio,
    sound: host.streamAudio && choice.sound,
  };
}

/** The single start a Go live submit makes; `null` when this device offers no quality. */
export function submitGoLive(
  choice: GoLiveChoiceState,
  host: GoLiveHost,
  deviceId: string | null,
  sourceId: string | null,
  start: ShareController["start"],
): Promise<ShareResult> | null {
  const request = goLiveStartRequest(choice, host, deviceId, sourceId);
  return request === null ? null : start(request);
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
    deviceId: null,
    quality: null,
    bestFor: "motion",
    sound: true,
  });
  const [working, setWorking] = useState(false);
  const [denied, setDenied] = useState(false);
  const [sourceId, setSourceId] = useState<string | null>(null);
  const videoInputs = useVideoInputs();
  const offersDevice = offersVideoDevice(capabilities);

  useEffect(() => {
    if (!open) return;
    let current = true;
    setHost(null);
    setDenied(false);
    setSourceId(null);
    const settle = (view: HostView) => {
      if (!current) return;
      const saved = readGoLiveChoice(accountStorage);
      // A source this device no longer offers gives way to one it does: a video device where the
      // screen is not captured (Linux), else the screen.
      const wanted = saved?.surface ?? "monitor";
      const supported: ShareSurface = !view.capabilities.canCapture
        ? "device"
        : wanted === "device" && !offersVideoDevice(view.capabilities)
          ? "monitor"
          : wanted;
      // Where the system asks for the kind, start at the screen, not at a window an earlier
      // choice on another picker happened to leave behind.
      const surface: ShareSurface =
        view.picker !== "system" || supported === "device" ? supported : "monitor";
      const offered = offeredPresets(view.capabilities, view.privacyMode, surface);
      setHost(view);
      setChoice(
        initialChoice(saved === null ? null : { ...saved, surface }, offered, view.privacyMode),
      );
    };
    getScreenShareSettings().then(
      (settings) =>
        settle({
          capabilities: withHostEstimates(capabilities, settings),
          privacyMode: settings.privacyMode,
          streamAudio: settings.streamAudio,
          picker: settings.picker,
        }),
      () => settle({ capabilities, privacyMode: false, streamAudio: false, picker: "system" }),
    );
    return () => {
      current = false;
    };
  }, [open, capabilities]);

  const offered = useMemo(
    () =>
      host === null ? [] : offeredPresets(host.capabilities, host.privacyMode, choice.surface),
    [host, choice.surface],
  );
  const devices = videoInputs.inputs;
  const deviceId = devices === null
    ? choice.deviceId
    : deviceToStream(devices, choice.deviceId, cameraChoiceStore.get());

  const unlockNames = () => {
    if (namesHidden(videoInputStore.getSnapshot())) void videoInputStore.unlockNames();
  };

  /** A change of source keeps the quality as far as the new source's presets offer it. */
  const change = (next: GoLiveChoiceState) => {
    if (next.surface !== choice.surface) setSourceId(null);
    if (next.surface === choice.surface || host === null) {
      setChoice(next);
      return;
    }
    if (next.surface === "device") unlockNames();
    const presets = offeredPresets(host.capabilities, host.privacyMode, next.surface);
    const wanted = next.quality ?? choice.quality;
    setChoice({ ...next, quality: wanted === null ? null : nearestQuality(presets, wanted) });
  };

  async function submit(): Promise<FormSubmitResult> {
    if (host === null || choice.quality === null) {
      return { ok: false, message: text.noQualityOffered };
    }
    // The system picker chooses the kind: a display share goes in as the screen (its default
    // tab); where the app asks the kind, a window choice is kept.
    const surface: ShareSurface =
      host.picker !== "system" || choice.surface === "device" ? choice.surface : "monitor";
    const started: GoLiveChoiceState = { ...choice, surface };
    const device = surface === "device";
    if (device && deviceId === null) return { ok: false, message: text.noVideoDevice };
    const quality = choice.quality;
    writeGoLiveChoice(accountStorage, {
      surface,
      deviceId: device ? deviceId : choice.deviceId,
      quality,
      bestFor: choice.bestFor,
      sound: choice.sound,
    });
    setWorking(true);
    setDenied(false);
    try {
      const pending = submitGoLive(started, host, deviceId, sourceId, (request) =>
        screenPublisher.start(request),
      );
      if (pending === null) return { ok: false, message: text.noQualityOffered };
      const result = await pending;
      if (result.ok || (result.reason === "busy" && screenPublisher.getState().phase !== "live")) {
        onClose();
        return { ok: true };
      }
      if (result.reason === "busy") return { ok: false, message: text.shareBusy };
      if (result.reason === "capture_denied") {
        setDenied(true);
        return undefined;
      }
      if (device && result.reason === "capture_failed") return { ok: false, message: text.deviceFailed };
      const message = shareFailureText(text, result);
      return message === null ? undefined : { ok: false, message };
    } finally {
      setWorking(false);
    }
  }

  const device = choice.surface === "device";
  return (
    <GoLiveDialogView
      open={open}
      description={description}
      choice={{ ...choice, deviceId }}
      offered={offered}
      privacyMode={host?.privacyMode ?? false}
      soundAvailable={host?.streamAudio ?? false}
      offersDevice={offersDevice}
      offersScreen={capabilities.canCapture}
      devices={devices}
      onDevicesOpen={unlockNames}
      {...(host?.picker === "list" ? { ownPicker: { value: sourceId, onChange: setSourceId } } : {})}
      picksKind={host?.picker === "kind"}
      loading={host === null}
      working={working}
      denied={denied}
      onOpenSettings={
        !device
          ? () => void openScreenRecordingSettings().catch(() => undefined)
          : canOpenAppSettings()
            ? () => openAppSettings("camera")
            : undefined
      }
      onChange={change}
      onSubmit={submit}
      onClose={onClose}
    />
  );
}
