import { CircleHelp } from "lucide-react";
import { useInRouterContext, useLocation } from "react-router";

import type { ProductLocationState } from "../../app/router/routeDescriptors";
import { useI18n } from "../../i18n/I18nProvider";
import { STICKER_GUIDE_URL } from "../../shared/links/externalLinks";
import { HubButton, HubIconButton } from "../../shared/ui/primitive/HubButton";
import { useLinkOpener } from "../messageBody/linkOpen";

/**
 * "How to make a sticker pack": opens the public guide through the one
 * external-link confirmation, so the site is named before the browser opens
 * it and a trusted site opens at once. The picker shows the small help icon;
 * Settings -> Stickers shows the same entry with its label.
 */
export function StickerGuideButton({ iconOnly = false }: { iconOnly?: boolean }) {
  return useInRouterContext() ? <RoutedStickerGuideButton iconOnly={iconOnly} /> : <PlainStickerGuideButton iconOnly={iconOnly} />;
}

function RoutedStickerGuideButton({ iconOnly }: { iconOnly: boolean }) {
  const accountId = (useLocation().state as Partial<ProductLocationState> | null)?.accountId ?? "";
  const openLink = useLinkOpener(accountId);
  return <StickerGuideButtonView iconOnly={iconOnly} onOpen={() => void openLink(STICKER_GUIDE_URL)} />;
}

/** A specimen outside the app router: the question still protects the browser. */
function PlainStickerGuideButton({ iconOnly }: { iconOnly: boolean }) {
  const openLink = useLinkOpener("");
  return <StickerGuideButtonView iconOnly={iconOnly} onOpen={() => void openLink(STICKER_GUIDE_URL)} />;
}

function StickerGuideButtonView({
  iconOnly,
  onOpen,
}: {
  iconOnly: boolean;
  onOpen(): void;
}) {
  const { messages } = useI18n();
  const label = messages.expressions.sticker.guide;
  return iconOnly ? (
    <HubIconButton label={label} icon={<CircleHelp aria-hidden="true" />} size="sm" onClick={onOpen} />
  ) : (
    <HubButton
      type="button"
      variant="ghost"
      size="sm"
      icon={<CircleHelp aria-hidden="true" size={14} />}
      onClick={onOpen}
    >
      {label}
    </HubButton>
  );
}
