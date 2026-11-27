import { anatomyProps } from "../../shared/ui/anatomy";
import { BarChart3, ChevronDown, ChevronUp, MonitorUp, SlidersHorizontal, Square, Volume2 } from "lucide-react";
import { useEffect, useState } from "react";

import {
  getScreenShareSettings,
  type ShareQuality,
  type StreamPeer,
} from "../../bridge/screenShareBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { formatNumber } from "../../i18n/format";
import { HubButton, HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubPopover } from "../../shared/ui/primitive/HubPopover";
import { HubSwitch } from "../../shared/ui/primitive/HubSwitch";

import { DrawRequestToasts } from "./DrawRequestToasts";
import { LiveBadge } from "./LiveBadge";
import { QualityFields } from "./QualityFields";
import { ShareLocalPreview } from "./ShareLocalPreview";
import { ShareViewers } from "./ShareViewers";
import type { PresetCapability } from "./capabilityProbe";
import { offeredPresets } from "./goLiveModel";
import { useLiveCardCollapsed } from "./liveCardPreference";
import type { PublishStats } from "./publishStats";
import { changeShareBestFor, changeShareQuality, changeShareSound, changeShareSource, stopShare } from "./shareActions";
import type { BestFor, ShareControllerState, ShareSurface } from "./shareController";
import { useScreenShareCapabilities, useShareHealthCause, useShareState } from "./useScreenShare";
import type { StreamHealthCause } from "./streamHealth";

/**
 * The Quality popover of a live share (T13, SS6): the same two fields as the Go Live modal, applied
 * as they are chosen -- the stream goes on, the encoder is reconfigured and viewers get a keyframe.
 * The fields are held while a change is in flight. What is offered follows the host's word on
 * privacy mode, asked when the popover opens.
 */
function QualityPopover({
  surface,
  quality,
  bestFor,
  changing,
  onChange,
  onBestFor,
}: {
  /** Whose presets the stream changes between: a video device's, or the screen's. */
  surface: ShareSurface;
  quality: ShareQuality | null;
  bestFor: BestFor;
  changing: boolean;
  onChange(quality: ShareQuality): void;
  onBestFor(bestFor: BestFor): void;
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
        // A popover's trigger is one plain button; this one wears an icon button's anatomy.
        render: (props) => (
          <button
            {...anatomyProps("button", {
...(props),
"type": "button",
"className": "hub-icon-button",
"data-scope": "icon-button",
"data-part": "root",
"data-size": "sm",
"data-tone": "neutral",
"data-share-part": "quality",
"aria-label": text.qualityLabel
})}
          >
            <span data-scope="icon-button" data-part="icon" aria-hidden="true" className="hub-has-scope hub-scope-icon-button hub-has-part hub-part-icon">
              <SlidersHorizontal size={16} />
            </span>
          </button>
        ),
      }}
      renderContent={() => (
        <QualityPopoverBody
          surface={surface}
          quality={quality}
          bestFor={bestFor}
          changing={changing}
          onChange={onChange}
          onBestFor={onBestFor}
        />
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
  surface,
  quality,
  bestFor,
  changing,
  onChange,
  onBestFor,
}: {
  /** Whose presets the stream changes between: a video device's, or the screen's. */
  surface: ShareSurface;
  quality: ShareQuality | null;
  bestFor: BestFor;
  changing: boolean;
  onChange(quality: ShareQuality): void;
  onBestFor(bestFor: BestFor): void;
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
  const offered: PresetCapability[] = offeredPresets(capabilities, privacyMode === true, surface);
  return (
    <div data-scope="share-quality" data-part="body" className="hub-has-scope hub-scope-share-quality hub-has-part hub-part-body">
      <QualityFields
        offered={offered}
        quality={quality}
        bestFor={bestFor}
        disabled={changing || privacyMode === null}
        onChange={onChange}
        onBestForChange={onBestFor}
      />
    </div>
  );
}

/**
 * The live share's numbers (M5; design 4.13): the last 10 s window of each encoding, as the
 * publisher measured it. Pure text, refreshed by the publisher's timer.
 */
function StatsPopover({ stats }: { stats: readonly PublishStats[] }) {
  const { messages, localeTag } = useI18n();
  const text = messages.screenShare;
  const number = (value: number, digits = 0) => formatNumber(value, localeTag, digits);
  const size = (value: { width: number; height: number } | null) =>
    value === null ? text.statsUnknown : `${number(value.width)}×${number(value.height)}`;
  return (
    <HubPopover
      label={text.stats}
      title={text.stats}
      closeLabel={text.statsClose}
      size="md"
      trigger={{
        render: (props) => (
          <button
            {...anatomyProps("button", {
              ...(props),
              "type": "button",
              "className": "hub-icon-button",
              "data-scope": "icon-button",
              "data-part": "root",
              "data-size": "sm",
              "data-tone": "neutral",
              "data-share-part": "stats",
              "aria-label": text.stats,
            })}
          >
            <span data-scope="icon-button" data-part="icon" aria-hidden="true" className="hub-has-scope hub-scope-icon-button hub-has-part hub-part-icon">
              <BarChart3 size={16} />
            </span>
          </button>
        ),
      }}
      renderContent={() => (
        <div data-scope="share-stats" data-part="body" className="hub-has-scope hub-scope-share-stats hub-has-part hub-part-body">
          {stats.length === 0 ? (
            <p data-scope="share-stats" data-part="empty" className="hub-has-scope hub-scope-share-stats hub-has-part hub-part-empty">
              {text.statsEmpty}
            </p>
          ) : (
            stats.map((entry) => (
              <section key={entry.encoding} data-scope="share-stats" data-part="encoding"
                className="hub-has-scope hub-scope-share-stats hub-has-part hub-part-encoding"
              >
                <p data-scope="share-stats" data-part="title" className="hub-has-scope hub-scope-share-stats hub-has-part hub-part-title">
                  {text.statsEncoding(entry.encoding)}
                </p>
                <p data-scope="share-stats" data-part="row" className="hub-has-scope hub-scope-share-stats hub-has-part hub-part-row">
                  {entry.path.kind === "page"
                    ? text.statsPathPage
                    : text.statsPathNative(entry.path.way, entry.path.encoder)}
                </p>
                <p data-scope="share-stats" data-part="row" data-numeric="" className="hub-has-scope hub-scope-share-stats hub-has-part hub-part-row">
                  {text.statsCapture(Math.round(entry.captureFps), size(entry.delivered), size(entry.asked))}
                </p>
                <p data-scope="share-stats" data-part="row" data-numeric="" className="hub-has-scope hub-scope-share-stats hub-has-part hub-part-row">
                  {text.statsEncode(
                    Math.round(entry.encodeFps),
                    Math.round(entry.repeatedFps),
                    number(entry.encodeMs, 1),
                  )}
                </p>
                <p data-scope="share-stats" data-part="row" data-numeric="" className="hub-has-scope hub-scope-share-stats hub-has-part hub-part-row">
                  {text.statsSent(Math.round(entry.sentFps))}
                </p>
                <p data-scope="share-stats" data-part="row" data-numeric="" className="hub-has-scope hub-scope-share-stats hub-has-part hub-part-row">
                  {text.statsBitrate(number(entry.bitrateBps / 1_000_000, 1), number(entry.bitsPerPixel, 3))}
                </p>
                <p data-scope="share-stats" data-part="row" data-numeric="" className="hub-has-scope hub-scope-share-stats hub-has-part hub-part-row">
                  {text.statsKeyframes(entry.keyframes)}
                </p>
                <p data-scope="share-stats" data-part="row" data-numeric="" className="hub-has-scope hub-scope-share-stats hub-has-part hub-part-row">
                  {text.statsDropped(
                    entry.droppedEncoderQueue + entry.droppedPipeline + entry.droppedHost,
                    entry.droppedEncoderQueue,
                    entry.droppedPipeline,
                    entry.droppedHost,
                  )}
                </p>
              </section>
            ))
          )}
        </div>
      )}
    />
  );
}

/**
 * The live section of the panel while this device shares (T13, SS6; `docs/design/screen-share.md`,
 * "What the user gets"), on one grid at one control height: the local preview with the LIVE badge
 * on its corner and, beside it, the quality and how many watch (opening who); Change source with
 * Quality at the row's end; the sound switch where the host captures the system's sound (SS7);
 * and Stop across the card's foot. Change source opens the picker again and the stream goes on;
 * a cancelled picker changes nothing. While the source, the quality or the sound is changing, and
 * once the share is stopping, the controls wait.
 *
 * Folded (#208), the card is one compact row: the live dot, "Sharing", who watches, Stop and the
 * chevron that unfolds it. The fold is this device's own choice (`liveCardPreference.ts`), shared
 * with the voice panel's docked Share button; only the card's content fades and slides, never its
 * height.
 */
export function ShareLiveSection({ nameOf }: { nameOf(accountId: string): string }) {
  const { messages } = useI18n();
  const text = messages.screenShare;
  const share = useShareState();
  const native = useScreenShareCapabilities()?.native === true;
  const healthCause = useShareHealthCause();
  const card = useLiveCardCollapsed();
  return (
    <>
    <DrawRequestToasts nameOf={nameOf} />
    <ShareLiveView
      share={share}
      healthCause={healthCause}
      nameOf={nameOf}
      showPreview={!native || share.surface === "device"}
      collapsed={card.collapsed}
      onToggleCollapsed={card.toggle}
      onStop={() => void stopShare()}
      onChangeSource={() => void changeShareSource()}
      onQuality={(quality) => void changeShareQuality(quality)}
      onBestFor={(bestFor) => void changeShareBestFor(bestFor)}
      onSound={(on) => void changeShareSound(on)}
      previewLabel={text.previewLabel}
    />
    </>
  );
}

/** The live section itself, presentational so it renders without the controller. */
export function ShareLiveView({
  share,
  nameOf,
  healthCause,
  previewLabel,
  showPreview = true,
  collapsed = false,
  onToggleCollapsed,
  onStop,
  onChangeSource,
  onQuality,
  onBestFor,
  onSound,
}: {
  share: Pick<
    ShareControllerState,
    | "phase"
    | "quality"
    | "encoding"
    | "viewers"
    | "changing"
    | "preview"
    | "sound"
    | "soundAvailable"
  > & {
    bestFor?: BestFor | null;
    stats?: PublishStats[];
    /** What is streamed; a video device has no picker to change it in. */
    surface?: ShareControllerState["surface"];
  };
  nameOf(accountId: string): string;
  /** What is wrong with the stream, for the badge's dot (`null`: nothing). */
  healthCause?: StreamHealthCause | null;
  previewLabel: string;
  /** `false` where Rust captures natively (macOS): the page holds no stream to preview. */
  showPreview?: boolean;
  /** Folded to the compact row; the choice is this device's (`liveCardPreference.ts`). */
  collapsed?: boolean;
  onToggleCollapsed(): void;
  onStop(): void;
  onChangeSource(): void;
  onQuality(quality: ShareQuality): void;
  onBestFor(bestFor: BestFor): void;
  onSound(on: boolean): void;
}) {
  const { messages } = useI18n();
  const text = messages.screenShare;
  const stopping = share.phase === "stopping";
  const held = share.changing || stopping;
  const viewers: readonly StreamPeer[] = share.viewers;
  const status = (
    <span data-scope="share-live" data-part="status" role="status" className="hub-has-scope hub-scope-share-live hub-has-part hub-part-status">
      <LiveBadge name="" label={text.youAreSharing} mode="static" size="md" healthCause={healthCause} />
    </span>
  );
  // The folded row's dot: the same sign at its smallest, without the badge's word.
  const compactStatus = (
    <span data-scope="share-live" data-part="status" role="status" className="hub-has-scope hub-scope-share-live hub-has-part hub-part-status">
      <LiveBadge name="" label={text.youAreSharing} mode="static" size="sm" compact healthCause={healthCause} />
    </span>
  );
  return (
    <section
      data-scope="share-live"
      data-part="root"
      data-state={share.phase}
      data-collapsed={collapsed ? "" : undefined}
      aria-label={text.panelLabel} className="hub-has-scope hub-scope-share-live hub-has-part hub-part-root"
    >
      {collapsed ? (
        <div data-scope="share-live" data-part="compact" className="hub-has-scope hub-scope-share-live hub-has-part hub-part-compact">
          {compactStatus}
          <span data-scope="share-live" data-part="compact-title" className="hub-has-scope hub-scope-share-live hub-has-part hub-part-compact-title">
            {text.sharing}
          </span>
          <ShareViewers viewers={viewers} nameOf={nameOf} compact />
          <HubIconButton
            size="sm"
            tone="danger"
            data-share-part="stop"
            label={text.stopLabel}
            aria-busy={stopping || undefined}
            disabled={stopping}
            icon={<Square size={16} aria-hidden="true" />}
            onClick={onStop}
          />
          <HubIconButton
            size="sm"
            data-share-part="expand"
            label={text.showShareDetails}
            aria-expanded={false}
            icon={<ChevronDown size={16} aria-hidden="true" />}
            onClick={onToggleCollapsed}
          />
        </div>
      ) : (
        <div data-scope="share-live" data-part="expanded" className="hub-has-scope hub-scope-share-live hub-has-part hub-part-expanded">
          <div
            data-scope="share-live"
            data-part="body"
            data-preview={showPreview ? undefined : "none"}
            className="hub-has-scope hub-scope-share-live hub-has-part hub-part-body"
          >
            {showPreview && (
              <div data-scope="share-live" data-part="preview" className="hub-has-scope hub-scope-share-live hub-has-part hub-part-preview">
                <ShareLocalPreview stream={share.preview} label={previewLabel} />
                {status}
              </div>
            )}
            <div data-scope="share-live" data-part="facts" className="hub-has-scope hub-scope-share-live hub-has-part hub-part-facts">
              {!showPreview && status}
              {share.quality !== null && (
                <p data-scope="share-live" data-part="quality-line" data-type="meta" data-numeric="" className="hub-has-scope hub-scope-share-live hub-has-part hub-part-quality-line">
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
            {share.surface !== "device" && (
              <HubButton
                variant="ghost"
                size="sm"
                icon={<MonitorUp size={16} aria-hidden="true" />}
                data-share-part="change-source"
                aria-label={text.changeSourceLabel}
                disabled={held}
                onClick={onChangeSource}
              >
                {text.changeSource}
              </HubButton>
            )}
            <div data-scope="share-live" data-part="actions-end" className="hub-has-scope hub-scope-share-live hub-has-part hub-part-actions-end">
              {showPreview && <StatsPopover stats={share.stats ?? []} />}
              <QualityPopover
                surface={share.surface === "device" ? "device" : "monitor"}
                quality={share.quality}
                bestFor={share.bestFor ?? "motion"}
                changing={held}
                onChange={onQuality}
                onBestFor={onBestFor}
              />
              <HubIconButton
                size="sm"
                data-share-part="collapse"
                label={text.hideShareDetails}
                aria-expanded
                icon={<ChevronUp size={16} aria-hidden="true" />}
                onClick={onToggleCollapsed}
              />
            </div>
          </div>
          {share.soundAvailable && (
            <div data-scope="share-live" data-part="sound" className="hub-has-scope hub-scope-share-live hub-has-part hub-part-sound">
              <HubSwitch
                checked={share.sound}
                disabled={held}
                label={<>
                  <Volume2 size={16} aria-hidden="true" />
                  <span data-type="button">{text.includeSound}</span>
                </>}
                onCheckedChange={onSound}
              />
            </div>
          )}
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
      )}
    </section>
  );
}
