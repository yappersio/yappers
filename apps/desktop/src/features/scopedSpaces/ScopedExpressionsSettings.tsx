import { useEffect, useState } from "react";

import {
  scopedExpressionsList,
  scopedGiphyRating,
  scopedGiphyRatingSet,
} from "../../bridge/scopedExpressionsBridge";
import { commandErrorCode } from "../../bridge/commandErrors";
import { useI18n } from "../../i18n/I18nProvider";
import { commandErrorMessage } from "../../i18n/commandErrors";
import { GIPHY_ENABLED } from "../expressions/giphyConfig";
import { HubSegmented } from "../../shared/ui/primitive/HubSegmented";
import { toast } from "../../shared/ui/overlay/toast";

/** The Space's GIF rating (only while GIPHY is shown) and sticker pack (design slice D2/D8). */
export function ScopedExpressionsSettings({ spaceId }: { spaceId: string }) {
  const { locale, messages } = useI18n();
  const text = messages.expressions;
  const [rating, setRating] = useState<"g" | "pg" | "pg-13" | null>(null);
  const [pack, setPack] = useState<{ count: number; max: number; enabled: boolean } | null>(null);
  const [saving, setSaving] = useState(false);

  useEffect(() => {
    let live = true;
    if (GIPHY_ENABLED) {
      scopedGiphyRating(spaceId)
        .then((value) => {
          if (live) setRating(value);
        })
        .catch(() => {
          if (live) setRating(null);
        });
    }
    scopedExpressionsList(spaceId)
      .then((value) => {
        if (live) setPack({ count: value.items.length, max: value.maxItems, enabled: value.enabled });
      })
      .catch(() => {
        if (live) setPack(null);
      });
    return () => {
      live = false;
    };
  }, [spaceId]);

  const choose = async (value: "g" | "pg" | "pg-13") => {
    if (value === rating || saving) return;
    setSaving(true);
    try {
      await scopedGiphyRatingSet(spaceId, value);
      setRating(value);
    } catch (error) {
      toast.show({
        tone: "danger",
        title: commandErrorMessage(locale, commandErrorCode(error)),
        owner: "expressions",
      });
    } finally {
      setSaving(false);
    }
  };

  return (
    <div
      data-scope="space-settings"
      data-part="expressions"
      className="hub-has-scope hub-scope-space-settings hub-has-part hub-part-expressions"
    >
      {GIPHY_ENABLED && (
        <div
          data-scope="space-settings"
          data-part="setting"
          className="hub-has-scope hub-scope-space-settings hub-has-part hub-part-setting"
        >
          <span
            data-scope="space-settings"
            data-part="setting-text"
            className="hub-has-scope hub-scope-space-settings hub-has-part hub-part-setting-text"
          >
            <b>{text.space.giphyRating}</b>
          </span>
          {rating === null ? null : (
            <HubSegmented
              label={text.space.giphyRating}
              value={rating}
              onValueChange={(value) => {
                if (value === "g" || value === "pg" || value === "pg-13") void choose(value);
              }}
              options={[
                { value: "g", label: text.space.giphyRatingG },
                { value: "pg", label: text.space.giphyRatingPg },
                { value: "pg-13", label: text.space.giphyRatingPg13 },
              ]}
            />
          )}
        </div>
      )}
      {pack !== null && (
        <div
          data-scope="space-settings"
          data-part="setting"
          className="hub-has-scope hub-scope-space-settings hub-has-part hub-part-setting"
        >
          <span
            data-scope="space-settings"
            data-part="setting-text"
            className="hub-has-scope hub-scope-space-settings hub-has-part hub-part-setting-text"
          >
            <b>{text.sticker.space.pack}</b>
            <span>
              {pack.enabled ? `${pack.count} / ${pack.max}` : text.sticker.space.notEnabled}
            </span>
          </span>
        </div>
      )}
    </div>
  );
}
