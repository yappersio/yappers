import { anatomyProps } from "../../shared/ui/anatomy";
import { MonitorUp, SlidersHorizontal, Square } from "lucide-react";
import { useEffect, useState } from "react";

import {
  getScreenShareSettings,
  type ShareQuality,
  type StreamPeer,
} from "../../bridge/screenShareBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubPopover } from "../../shared/ui/primitive/HubPopover";
import { HubSwitch } from "../../shared/ui/primitive/HubSwitch";

import { LiveBadge } from "./LiveBadge";
import { QualityFields } from "./QualityFields";
import { ShareLocalPreview } from "./ShareLocalPreview";
import { ShareViewers } from "./ShareViewers";
import type { PresetCapability } from "./capabilityProbe";
import { offeredPresets } from "./goLiveModel";
import { changeShareQuality, changeShareSound, changeShareSource, stopShare } from "./shareActions";
import type { ShareControllerState } from "./shareController";
import { useScreenShareCapabilities, useShareHealthCause, useShareState } from "./useScreenShare";
import type { StreamHealthCause } from "./streamHealth";

/**
 * The Quality popover of a live share (T13, SS6): the same two fields as the Go Live modal, applied
 * as they are chosen -- the stream goes on, the encoder is reconfigured and viewers get a keyframe.
 * The fields are held while a change is in flight. What is offered follows the host's word on
 * privacy mode, asked when the popover opens.
 */
function QualityPopover({
  quality,
  changing,
  onChange,
}: {
  quality: ShareQuality | null;
  changing: boolean;
  onChange(quality: ShareQuality): void;
}) {
  const { messages } = useI18n();
  const text = messages.screenShare;
  return (
    <HubPopover
      label={text.qualityLabel}
      title={text.qualityLabel}
      description={text.qualityHint}
      closeLabel={text.viewersClose}
      size="md"
      trigger={{
        // A popover's trigger is one plain button; this one wears a button's anatomy, the same
        // size as Change source beside it.
        render: (props) => (
          <button
            {...anatomyProps("button", {
...(props),
"type": "button",
"className": "hub-button",
"data-scope": "button",
"data-part": "root",
"data-variant": "secondary",
"data-size": "sm",
"data-state": "idle",
"data-share-part": "quality",
"aria-label": text.qualityLabel
})}
          >
            <span data-scope="button" data-part="icon" aria-hidden="true" className="hub-has-scope hub-scope-button hub-has-part hub-part-icon">
              <SlidersHorizontal size={16} />
            </span>
            <span data-scope="button" data-part="label-stack" className="hub-has-scope hub-scope-button hub-has-part hub-part-label-stack">
              <span data-scope="button" data-part="label" data-type="button" data-truncate="" className="hub-has-scope hub-scope-button hub-has-part hub-part-label">
                {text.quality}
              </span>
            </span>
          </button>
        ),
      }}
      renderContent={() => (
        <QualityPopoverBody quality={quality} changing={changing} onChange={onChange} />
      )}
    />
  );
}

/**
 * What the popover holds; it mounts when the popover opens, so it asks the host then. The fields
 * are there from the first paint (the popover measures its content once), held until the host has
 * said whether privacy mode limits them.
 */
function QualityPopoverBody({
  quality,
  changing,
  onChange,
}: {
  quality: ShareQuality | null;
  changing: boolean;
  onChange(quality: ShareQuality): void;
}) {
  const capabilities = useScreenShareCapabilities();
  const [privacyMode, setPrivacyMode] = useState<boolean | null>(null);
  useEffect(() => {
    let current = true;
    getScreenShareSettings().then(
      (settings) => current && setPrivacyMode(settings.privacyMode),
      () => current && setPrivacyMode(false),
    );
    return () => {
      current = false;
    };
  }, []);
  if (capabilities === null || quality === null) return null;
  const offered: PresetCapability[] = offeredPresets(capabilities, privacyMode === true);
  return (
    <div data-scope="share-quality" data-part="body" className="hub-has-scope hub-scope-share-quality hub-has-part hub-part-body">
      <QualityFields
        offered={offered}
        quality={quality}
        disabled={changing || privacyMode === null}
        onChange={onChange}
      />
    </div>
  );
}

/**
 * The live section of the panel while this device shares (T13, SS6; `docs/design/screen-share.md`,
 * "What the user gets"), on one grid at one control height: the LIVE badge, what is shared and a
 * compact Stop; the local preview and how many watch (opening who); Change source and Quality as
 * two equal buttons; and the sound switch where the host captures the system's sound (SS7).
 * Change source opens the picker again and the stream goes on; a cancelled picker changes nothing. While the source, the quality or the sound is changing,
 * and once the share is stopping, the controls wait.
 */
export function ShareLiveSection({ nameOf }: { nameOf(accountId: string): string }) {
  const { messages } = useI18n();
  const text = messages.screenShare;
  const share = useShareState();
  const native = useScreenShareCapabilities()?.native === true;
  const healthCause = useShareHealthCause();
  return (
    <ShareLiveView
      share={share}
      healthCause={healthCause}
      nameOf={nameOf}
      showPreview={!native}
      onStop={() => void stopShare()}
      onChangeSource={() => void changeShareSource()}
      onQuality={(quality) => void changeShareQuality(quality)}
      onSound={(on) => void changeShareSound(on)}
      previewLabel={text.previewLabel}
    />
  );
}

/** The live section itself, presentational so it renders without the controller. */
export function ShareLiveView({
  share,
  nameOf,
  healthCause,
  previewLabel,
  showPreview = true,
  onStop,
  onChangeSource,
  onQuality,
  onSound,
}: {
  share: Pick<
    ShareControllerState,
    | "phase"
    | "surface"
    | "quality"
    | "encoding"
    | "viewers"
    | "changing"
    | "preview"
    | "sound"
    | "soundAvailable"
  >;
  nameOf(accountId: string): string;
  /** What is wrong with the stream, for the badge's dot (`null`: nothing). */
  healthCause?: StreamHealthCause | null;
  previewLabel: string;
  /** `false` where Rust captures natively (macOS): the page holds no stream to preview. */
  showPreview?: boolean;
  onStop(): void;
  onChangeSource(): void;
  onQuality(quality: ShareQuality): void;
  onSound(on: boolean): void;
}) {
  const { messages } = useI18n();
  const text = messages.screenShare;
  const stopping = share.phase === "stopping";
  const held = share.changing || stopping;
  const viewers: readonly StreamPeer[] = share.viewers;
  return (
    <section
      data-scope="share-live"
      data-part="root"
      data-state={share.phase}
      aria-label={text.panelLabel} className="hub-has-scope hub-scope-share-live hub-has-part hub-part-root"
    >
      <div data-scope="share-live" data-part="head" className="hub-has-scope hub-scope-share-live hub-has-part hub-part-head">
        <LiveBadge
          name=""
          label={text.youAreLive}
          mode="static"
          size="md"
          healthCause={healthCause}
        />
        <p data-scope="share-live" data-part="title" data-type="body" role="status" className="hub-has-scope hub-scope-share-live hub-has-part hub-part-title">
          {share.surface === "window" ? text.window : text.screen}
        </p>
        <HubButton
          variant="danger"
          size="sm"
          icon={<Square size={16} aria-hidden="true" />}
          data-share-part="stop"
          aria-label={text.stopLabel}
          state={stopping ? "busy" : "idle"}
          onClick={onStop}
        >
          {text.stop}
        </HubButton>
      </div>
      <div
        data-scope="share-live"
        data-part="body"
        data-preview={showPreview ? undefined : "none"}
        className="hub-has-scope hub-scope-share-live hub-has-part hub-part-body"
      >
        {showPreview && (
          <div data-scope="share-live" data-part="preview" className="hub-has-scope hub-scope-share-live hub-has-part hub-part-preview">
            <ShareLocalPreview stream={share.preview} label={previewLabel} />
          </div>
        )}
        <div data-scope="share-live" data-part="facts" className="hub-has-scope hub-scope-share-live hub-has-part hub-part-facts">
          {share.quality !== null && (
            <p data-scope="share-live" data-part="quality-line" data-type="micro" data-numeric="" className="hub-has-scope hub-scope-share-live hub-has-part hub-part-quality-line">
              {text.qualitySummary(
                text.resolutionName(share.quality.resolution),
                share.quality.frameRate,
              )}
            </p>
          )}
          <ShareViewers viewers={viewers} nameOf={nameOf} />
        </div>
      </div>
      <div data-scope="share-live" data-part="actions" className="hub-has-scope hub-scope-share-live hub-has-part hub-part-actions">
        <HubButton
          variant="secondary"
          size="sm"
          icon={<MonitorUp size={16} aria-hidden="true" />}
          data-share-part="change-source"
          aria-label={text.changeSourceLabel}
          disabled={held}
          onClick={onChangeSource}
        >
          {text.changeSource}
        </HubButton>
        <QualityPopover quality={share.quality} changing={held} onChange={onQuality} />
      </div>
      {share.soundAvailable && (
        <div data-scope="share-live" data-part="sound" className="hub-has-scope hub-scope-share-live hub-has-part hub-part-sound">
          <HubSwitch
            checked={share.sound}
            disabled={held}
            label={text.includeSound}
            onCheckedChange={onSound}
          />
        </div>
      )}
    </section>
  );
}
