import { useId } from "react";

import {
  type ShareFrameRate,
  type ShareQuality,
  type ShareResolution,
} from "../../bridge/screenShareBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { HubSegmented } from "../../shared/ui/primitive/HubSegmented";

import type { PresetCapability } from "./capabilityProbe";
import { offeredFrameRates, offeredResolutions, withResolution } from "./goLiveModel";
import type { BestFor } from "./shareController";

/**
 * The resolution and the frame rate of a stream (T13, SS6; `docs/design/screen-share.md`,
 * "Presets"), chosen apart, as two segmented groups: the Go Live modal's fields, and the live
 * panel's Quality popover. Only what `offered` holds is there (`goLiveModel.ts`): a resolution
 * that keeps no frame rate on this device is not shown, and a frame rate an encoder does not take
 * at the chosen resolution is not either -- choosing a resolution keeps the frame rate as far as
 * that resolution offers it.
 */
export function QualityFields({
  offered,
  quality,
  bestFor,
  showBestFor = true,
  disabled = false,
  onChange,
  onBestForChange,
}: {
  offered: readonly PresetCapability[];
  quality: ShareQuality;
  bestFor: BestFor;
  /** `false` where the host cannot take the choice yet (the native screen capture). */
  showBestFor?: boolean;
  disabled?: boolean;
  onChange(quality: ShareQuality): void;
  onBestForChange(bestFor: BestFor): void;
}) {
  const { messages } = useI18n();
  const text = messages.screenShare;
  const resolutionId = useId();
  const frameRateId = useId();
  const bestForId = useId();
  const resolutions = offeredResolutions(offered);
  const frameRates = offeredFrameRates(offered, quality.resolution);
  if (resolutions.length === 0) return null;
  return (
    <div data-scope="quality-fields" data-part="root"
      className="hub-has-scope hub-scope-quality-fields hub-has-part hub-part-root"
    >
      <div data-scope="quality-fields" data-part="field"
        className="hub-has-scope hub-scope-quality-fields hub-has-part hub-part-field"
      >
        <span id={resolutionId} data-scope="quality-fields" data-part="label"
          className="hub-has-scope hub-scope-quality-fields hub-has-part hub-part-label"
        >
          {text.resolution}
        </span>
        <HubSegmented
          aria-labelledby={resolutionId}
          disabled={disabled}
          options={resolutions.map((resolution) => ({
            value: resolution,
            label: text.resolutionName(resolution),
          }))}
          value={quality.resolution}
          onValueChange={(value) =>
            onChange(withResolution(offered, quality, value as ShareResolution))
          }
        />
      </div>
      <div data-scope="quality-fields" data-part="field"
        className="hub-has-scope hub-scope-quality-fields hub-has-part hub-part-field"
      >
        <span id={frameRateId} data-scope="quality-fields" data-part="label"
          className="hub-has-scope hub-scope-quality-fields hub-has-part hub-part-label"
        >
          {text.frameRate}
        </span>
        <HubSegmented
          aria-labelledby={frameRateId}
          disabled={disabled}
          options={frameRates.map((frameRate) => ({
            value: String(frameRate),
            label: text.frameRateName(frameRate),
          }))}
          value={String(quality.frameRate)}
          onValueChange={(value) =>
            onChange({
              resolution: quality.resolution,
              frameRate: Number(value) as ShareFrameRate,
              bestFor: quality.bestFor,
            })
          }
        />
      </div>
      {showBestFor && (
        <div data-scope="quality-fields" data-part="field"
          className="hub-has-scope hub-scope-quality-fields hub-has-part hub-part-field"
        >
          <span id={bestForId} data-scope="quality-fields" data-part="label"
            className="hub-has-scope hub-scope-quality-fields hub-has-part hub-part-label"
          >
            {text.bestFor}
          </span>
          <HubSegmented
            aria-labelledby={bestForId}
            disabled={disabled}
            options={[
              { value: "motion", label: text.smoothMotion },
              { value: "text", label: text.sharpText },
            ]}
            value={bestFor}
            onValueChange={(value) => onBestForChange(value as BestFor)}
          />
        </div>
      )}
    </div>
  );
}
