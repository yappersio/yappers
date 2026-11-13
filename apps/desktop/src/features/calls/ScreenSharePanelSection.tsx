import { callMediaRuntime } from "./callMediaRuntime";
import { toast } from "../../shared/ui/overlay/toast";
import { callMessages } from "../../i18n/callMessages";
import { isCameraShare } from "../screenShare/cameraActions";
import { shareController } from "../screenShare/shareController";
import { Eye, ScreenShare, ScreenShareOff } from "lucide-react";
import { CloseIcon } from "../../shared/ui/icons/HubIcons";
import { useState, type ReactNode } from "react";

import type { StreamPeer } from "../../bridge/screenShareBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { HubButton, HubIconButton } from "../../shared/ui/primitive/HubButton";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";

import { GoLiveDialog } from "../screenShare/GoLiveDialog";
import { ShareLiveSection } from "../screenShare/ShareLiveSection";
import type { ScreenShareCapabilities } from "../screenShare/capabilityProbe";
import { stopShare } from "../screenShare/shareActions";
import { useScreenShareCapabilities, useShareState,
  useWatchState } from "../screenShare/useScreenShare";

/** Whether the Go Live modal is open: the panel's button and the stage's button each hold one. */
function useGoLive() {
  const [open, setOpen] = useState(false);
  return { open, show: () => setOpen(true), hide: () => setOpen(false) };
}

/**
 * The screen sharing of the voice panel (T13, SS6; `docs/design/screen-share.md`, "What the user
 * gets"), for a Space voice channel and a DM call alike:
 *   - "Share screen", hidden where this device cannot capture (`canCapture`) and until the call
 *     has connected (`canShare`), turns this device's camera off and opens the Go Live modal; it
 *     shows busy while the source picker is open and the share starts, so a second picker cannot
 *     open;
 *   - while this device shares, the live section takes its place (`ShareLiveSection`);
 *   - while this device watches a stream, a line names it, with Stop watching, which returns the
 *     call to its cameras.
 * `description` is the modal's sentence (who the stream goes to), `nameOf` names an account the way
 * the call does, `sharerName` names the device watched. Without `shareButton` the panel holds Share
 * screen as one of its keys (`ShareScreenIconButton`), and the section keeps the rest.
 */
export function ScreenSharePanelSection({
  description,
  canShare,
  nameOf,
  sharerName,
  onOpenStage,
  shareButton = true,
}: {
  description: string;
  canShare: boolean;
  nameOf(accountId: string): string;
  sharerName(sharer: StreamPeer): string;
  /** Opens the stage the stream shows on, from the watching line. */
  onOpenStage?(): void;
  /** Shows the Share screen button; `false` where the panel's keys hold it. */
  shareButton?: boolean;
}) {
  const capabilities = useScreenShareCapabilities();
  const share = useShareState();
  const watch = useWatchState();
  const goLive = useGoLive();
  const mobile = isMobileRuntime();
  const canCapture = shareButton && !mobile && capabilities?.canCapture === true;
  // A DM call's camera is no screen share: the call view shows it, and the watch of it.
  const camera = share.surface === "camera";
  const watched =
    watch.phase !== "idle" && watch.info?.source !== "camera" ? watch.sharer : null;
  return (
    <ScreenSharePanelView
      canCapture={canCapture}
      canShare={canShare}
      sharing={!camera && (share.phase === "live" || share.phase === "stopping")}
      starting={!camera && (share.phase === "picking" || share.phase === "starting")}
      watchedName={watched === null ? null : sharerName(watched)}
      live={<ShareLiveSection nameOf={nameOf} />}
      dialog={
        capabilities !== null && canCapture ? (
          <GoLiveDialog
            open={goLive.open}
            onClose={goLive.hide}
            description={description}
            capabilities={capabilities}
          />
        ) : null
      }
      onShare={() => void prepareScreenShare().then(goLive.show)}
      onOpenStage={onOpenStage}
      onStopWatching={() => callMediaRuntime.showCameras()}
    />
  );
}

/** The section itself, presentational so it renders without the controllers. */
export function ScreenSharePanelView({
  canCapture,
  canShare,
  sharing,
  starting,
  watchedName,
  live,
  dialog,
  onShare,
  onOpenStage,
  onStopWatching,
}: {
  /** This device can share its screen at all: without it the button is not there. */
  canCapture: boolean;
  /** The call has connected: until then the button waits. */
  canShare: boolean;
  /** This device shares: the live section replaces the button. */
  sharing: boolean;
  /** The picker is open or the share is starting. */
  starting: boolean;
  /** Who this device watches, in the call's words; `null` when it watches nobody. */
  watchedName: string | null;
  live: ReactNode;
  dialog: ReactNode;
  onShare(): void;
  onOpenStage?(): void;
  onStopWatching(): void;
}) {
  const { messages } = useI18n();
  const text = messages.screenShare;
  if (!canCapture && !sharing && watchedName === null) return null;
  return (
    <div data-scope="share-panel" data-part="root"
      className="hub-has-scope hub-scope-share-panel hub-has-part hub-part-root"
    >
      {sharing ? (
        live
      ) : (
        canCapture && (
          <HubButton
            variant="secondary"
            size="sm"
            icon={<ScreenShare size={16} aria-hidden="true" />}
            data-share-part="share"
            state={starting ? "busy" : "idle"}
            disabled={!canShare}
            onClick={onShare}
          >
            {text.shareScreen}
          </HubButton>
        )
      )}
      {watchedName !== null && (
        <div data-scope="share-watching" data-part="root"
          className="hub-has-scope hub-scope-share-watching hub-has-part hub-part-root"
        >
          <Eye size={14} aria-hidden="true" />
          <button
            type="button"
            data-scope="share-watching"
            data-part="name"
            aria-label={`${text.openStage}: ${watchedName}`}
            disabled={onOpenStage === undefined}
            onClick={onOpenStage}
            className="hub-has-scope hub-scope-share-watching hub-has-part hub-part-name"
          >
            <span data-truncate="" data-user-text="">
              {text.watchingNow(watchedName)}
            </span>
          </button>
          <HubIconButton
            size="md"
            data-share-part="stop-watching"
            label={text.stopWatchingLabel(watchedName)}
            icon={<CloseIcon size={14} />}
            onClick={onStopWatching}
          />
        </div>
      )}
      {dialog}
    </div>
  );
}

/**
 * The Share screen button of the stage's call controls (the mockups' dock; T13, SS6), an icon
 * button: it turns the camera off and opens the Go Live modal, waits while the share starts, and
 * while this device shares it is pressed and stops the share. Where the caller gives
 * `onSharingPress`, the pressed button folds or unfolds the voice panel's live card instead
 * (#208); the Stop in that card stays the way to end the share. The host shows it only where
 * `useShareScreenAvailable`; `tabIndex` is the toolbar's roving stop. Among the voice panel's keys
 * (Horizon's dock) it also carries their `data-voice-part`, so it takes their look.
 */
export function ShareScreenIconButton({
  description,
  canShare,
  size = "lg",
  part,
  voicePart,
  tabIndex,
  onSharingPress,
  sharingDetailsShown = false,
}: {
  description: string;
  canShare: boolean;
  size?: "md" | "lg";
  part: string;
  voicePart?: string;
  tabIndex?: number;
  /** While sharing, folds or unfolds the live card instead of stopping the share. */
  onSharingPress?(): void;
  /** Whether that card is unfolded, for the pressed button's name and state. */
  sharingDetailsShown?: boolean;
}) {
  const { messages } = useI18n();
  const text = messages.screenShare;
  const capabilities: ScreenShareCapabilities | null = useScreenShareCapabilities();
  const share = useShareState();
  const goLive = useGoLive();
  const camera = share.surface === "camera";
  const sharing = !camera && (share.phase === "live" || share.phase === "stopping");
  const starting = !camera && (share.phase === "picking" || share.phase === "starting");
  const foldsCard = sharing && onSharingPress !== undefined;
  const label = sharing
    ? foldsCard
      ? (sharingDetailsShown ? text.hideShareDetails : text.showShareDetails)
      : text.stopLabel
    : text.shareScreen;
  const iconSize = size === "lg" ? 20 : 18;
  if (isMobileRuntime()) return null;
  return (
    <>
      <HubIconButton
        size={size}
        tabIndex={tabIndex}
        data-share-part={part}
        data-voice-part={voicePart}
        label={label}
        pressed={sharing}
        aria-expanded={foldsCard ? sharingDetailsShown : undefined}
        disabled={starting || share.phase === "stopping" || (!sharing && !canShare)}
        icon={sharing ? <ScreenShareOff size={iconSize} /> : <ScreenShare size={iconSize} />}
        onClick={() => {
          if (!sharing) {
            void prepareScreenShare().then(goLive.show);
          } else if (onSharingPress !== undefined) {
            onSharingPress();
          } else {
            void stopShare();
          }
        }}
      />
      {capabilities !== null && capabilities.canCapture && (
        <GoLiveDialog
          open={goLive.open}
          onClose={goLive.hide}
          description={description}
          capabilities={capabilities}
        />
      )}
    </>
  );
}

/** Consume camera consent before opening the native screen picker. */
async function prepareScreenShare(): Promise<void> {
  const camera = isCameraShare(shareController.getState());
  await callMediaRuntime.cameraOff();
  if (camera) void toast.show({ tone: "info",
    title: callMessages().screenShare.cameraStoppedForScreen });
}
