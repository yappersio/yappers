import { Image, Smile, Sticker } from "lucide-react";
import { useEffect, useId, useRef, useState, type MouseEventHandler } from "react";
import { createPortal } from "react-dom";

import { useI18n } from "../../i18n/I18nProvider";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { anatomyProps } from "../../shared/ui/anatomy";
import { HubButton, HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubPopover } from "../../shared/ui/primitive/HubPopover";
import { HubSegmented } from "../../shared/ui/primitive/HubSegmented";
import { useLayer } from "../../shared/ui/overlay/layerStack";
import { playMorph } from "../../shared/ui/overlay/useHubFloating";
import { useLayerRoot } from "../../shared/ui/overlay/useLayerRoot";
import { mobileHaptic } from "../../mobile/mobileHaptic";
import { mobileReducedMotion } from "../../mobile/mobileSpring";
import { EmojiPickerBody } from "../composer/EmojiPicker";
import { useConnectionPrivacy } from "../connectionPrivacy/connectionPrivacyStore";
import { GifTab } from "./GifTab";
import { defaultGifProvider } from "./gifProviderRegistry";
import { useGifKeyPresence } from "./gifKeyPresenceStore";
import { DM_GIPHY_RATING, pickerGiphyRating, type GiphyRatingCode } from "./giphyRating";
import { StickerGuideButton } from "./StickerGuideButton";
import { StickerTab, type PickedSticker, type StickerSpaceContext } from "./StickerTab";
import { giphyAllowed, needsGifPrivacy } from "./expressionSessionStore";
import { HubCheckbox } from "../../shared/ui/primitive/HubCheckbox";
import { HubDialog } from "../../shared/ui/overlay/HubDialog";
import {
  EXPRESSION_TABS,
  useExpressionSession,
  type ExpressionTab,
} from "./expressionSessionStore";
import giphyBadge from "../../assets/giphy-powered-by-badge.png";
import "./expressions.css";

/** One GIF the picker picked, as GIPHY named it. */
export interface PickedGif {
  id: string;
  title: string;
  animatedUrl: string;
  stillUrl: string;
  width: number;
  height: number;
}

export interface ExpressionPickerProps {
  onPickEmoji(emoji: string): void;
  /** Sends the pick immediately as its own message; the draft stays. */
  onSendGif?(gif: PickedGif): void | Promise<void>;
  onSendSticker?(sticker: PickedSticker): void | Promise<void>;
  /** The Space the composer writes into: enables its sticker pack. */
  space?: StickerSpaceContext;
  disabled?: boolean;
  onOpenChange?(open: boolean): void;
  portal?: boolean;
  defaultOpen?: boolean;
  /** Test and preview seam: the tab a fresh body shows. */
  initialTab?: ExpressionTab;
}

const TAB_ICONS = { gif: Image, sticker: Sticker, emoji: Smile } as const;
const TAB_LABEL_KEYS = { gif: "gif", sticker: "stickers", emoji: "emoji" } as const;

/**
 * The composer's one expressions trigger: a popover on desktop and a sheet on
 * a phone, with GIFs, Stickers and Emoji tabs. The emoji tab is the existing
 * emoji body unchanged; the last tab is remembered for the session only.
 */
export function ExpressionPicker({
  onPickEmoji,
  onSendGif,
  onSendSticker,
  space,
  disabled = false,
  onOpenChange,
  portal = true,
  defaultOpen = false,
  initialTab,
}: ExpressionPickerProps) {
  const { messages } = useI18n();
  const text = messages.expressions;
  const [open, setOpen] = useState(defaultOpen);
  const change = (value: boolean) => {
    setOpen(value);
    onOpenChange?.(value);
  };
  useEffect(() => {
    if (disabled && open) change(false);
  }, [disabled, open]);
  if (isMobileRuntime() && portal) {
    return (
      <>
        <TriggerButton
          disabled={disabled}
          open={open}
          onClick={() => change(!open)}
          label={text.trigger}
        />
        {open && (
          <MobileExpressionSheet
            onClose={() => change(false)}
            onPickEmoji={onPickEmoji}
            onSendGif={onSendGif}
            onSendSticker={onSendSticker}
            space={space}
            initialTab={initialTab}
          />
        )}
      </>
    );
  }
  return (
    <HubPopover
      label={text.pickerLabel}
      size="lg"
      disabled={disabled}
      portal={portal}
      lightFocus
      ownedElements={() =>
        Array.from(document.querySelectorAll<HTMLElement>('[data-scope="dialog"][data-part="root"]'))
      }
      defaultOpen={defaultOpen}
      onOpenChange={change}
      trigger={{
        render: (props) => (
          <button
            {...anatomyProps("button", {
              ...props,
              type: "button",
              className: "hub-icon-button hub-icon-button-md",
              "data-scope": "icon-button",
              "data-part": "root",
              "data-size": "md",
              "data-tone": "neutral",
              "data-action": "emoji",
              "aria-label": text.trigger,
            })}
            disabled={disabled}
          >
            <span
              data-scope="icon-button"
              data-part="icon"
              aria-hidden="true"
              className="hub-has-scope hub-scope-icon-button hub-has-part hub-part-icon"
            >
              <Smile />
            </span>
          </button>
        ),
      }}
      renderContent={({ close }) => (
        <ExpressionPickerBody
          onClose={(options) => close(options)}
          onPickEmoji={onPickEmoji}
          onSendGif={onSendGif}
          onSendSticker={onSendSticker}
          space={space}
          initialTab={initialTab}
        />
      )}
    />
  );
}

function TriggerButton({
  disabled,
  open,
  onClick,
  label,
  ...props
}: {
  disabled?: boolean;
  open?: boolean;
  onClick?: MouseEventHandler<HTMLButtonElement>;
  label: string;
  [key: string]: unknown;
}) {
  return (
    <button
      {...anatomyProps("button", {
        ...props,
        type: "button",
        className: "hub-icon-button hub-icon-button-md",
        "data-scope": "icon-button",
        "data-part": "root",
        "data-size": "md",
        "data-tone": "neutral",
        "data-action": "emoji",
        "aria-label": label,
        "aria-haspopup": "dialog",
        "aria-expanded": open === true,
      })}
      disabled={disabled}
      onClick={onClick}
    >
      <span
        data-scope="icon-button"
        data-part="icon"
        aria-hidden="true"
        className="hub-has-scope hub-scope-icon-button hub-has-part hub-part-icon"
      >
        <Smile />
      </span>
    </button>
  );
}

/**
 * The tab the picker shows after Cancel in the GIF privacy dialog (review
 * M11): a picker that opened on the GIF tab falls back to Emoji, so it never
 * sits on an unconfirmed GIF tab; a switch that was refused keeps its tab.
 */
export function tabAfterGifCancel(tab: ExpressionTab): ExpressionTab {
  return tab === "gif" ? "emoji" : tab;
}

/** The tabs the picker offers: GIFs only while its provider has a saved key. */
export function expressionTabs(hasGifKey: boolean): readonly ExpressionTab[] {
  return hasGifKey ? EXPRESSION_TABS : EXPRESSION_TABS.filter((tab) => tab !== "gif");
}

/** Tabs plus the active tab's body. Each tab owns its search. */
export function ExpressionPickerBody({
  onPickEmoji,
  onSendGif,
  onSendSticker,
  space,
  onClose,
  initialTab,
}: {
  onPickEmoji(emoji: string): void;
  onSendGif?(gif: PickedGif): void | Promise<void>;
  onSendSticker?(sticker: PickedSticker): void | Promise<void>;
  space?: StickerSpaceContext;
  onClose?(options?: { focus?: "preserve" | "trigger" }): void;
  initialTab?: ExpressionTab;
}) {
  const { messages } = useI18n();
  const text = messages.expressions;
  const storedTab = useExpressionSession((state) => state.lastTab);
  const setTab = useExpressionSession((state) => state.setLastTab);
  const confirmed = useExpressionSession((state) => state.pickerConfirmed);
  const confirmPicker = useExpressionSession((state) => state.confirmPicker);
  const { settings } = useConnectionPrivacy();
  const gifProvider = defaultGifProvider();
  const gifKeyPresent = useGifKeyPresence((state) => state.present[gifProvider.id] === true);
  const refreshGifKey = useGifKeyPresence((state) => state.refresh);
  const [privacyOpen, setPrivacyOpen] = useState(false);
  const [allowedThisOpen, setAllowedThisOpen] = useState(false);
  const tabs = expressionTabs(gifKeyPresent);
  const requestedTab = initialTab ?? storedTab;
  const tab = tabs.includes(requestedTab) ? requestedTab : "emoji";
  const spaceId = space?.spaceId;
  useEffect(() => {
    void refreshGifKey(gifProvider.id);
  }, [gifProvider.id, refreshGifKey]);
  // Review H4: read once per open, before the GIF tab makes any request.
  const [rating, setRating] = useState<GiphyRatingCode | null>(
    spaceId === undefined ? DM_GIPHY_RATING : null,
  );
  useEffect(() => {
    let live = true;
    void pickerGiphyRating(spaceId).then((value) => {
      if (live) setRating(value);
    });
    return () => {
      live = false;
    };
  }, [spaceId]);
  const chooseTab = (next: ExpressionTab) => {
    if (!tabs.includes(next)) return;
    if (next !== "gif" || allowedThisOpen || !needsGifPrivacy(settings, confirmed)) {
      setTab(next);
      setPrivacyOpen(false);
      return;
    }
    // The dialog comes before any request; Cancel leaves the previous tab.
    setPrivacyOpen(true);
  };
  useEffect(() => {
    if (tab === "gif" && !allowedThisOpen && needsGifPrivacy(settings, confirmed)) {
      setPrivacyOpen(true);
    }
  }, [tab, settings, confirmed, allowedThisOpen]);
  return (
    <div
      data-scope="expression-picker"
      data-part="root"
      className="hub-has-scope hub-scope-expression-picker hub-has-part hub-part-root"
    >
      <div
        data-scope="expression-picker"
        data-part="tabs"
        className="hub-has-scope hub-scope-expression-picker hub-has-part hub-part-tabs"
      >
        <HubSegmented
          label={text.pickerLabel}
          value={tab}
          onValueChange={(value) => {
            const next = EXPRESSION_TABS.find((candidate) => candidate === value);
            if (next !== undefined) chooseTab(next);
          }}
          options={tabs.map((value) => {
            const Icon = TAB_ICONS[value];
            return {
              value,
              label: (
                <>
                  <Icon aria-hidden="true" />
                  <span>{text.tabs[TAB_LABEL_KEYS[value]]}</span>
                </>
              ),
            };
          })}
        />
        {tab === "sticker" && <StickerGuideButton iconOnly />}
      </div>
      <div
        data-scope="expression-picker"
        data-part="body"
        className="hub-has-scope hub-scope-expression-picker hub-has-part hub-part-body"
      >
        {tab === "emoji" ? (
          <EmojiPickerBody
            onPick={onPickEmoji}
            onClose={onClose === undefined ? undefined : () => onClose()}
          />
        ) : tab === "gif" ? (
          <GifTab
            confirmed={giphyAllowed(settings) || confirmed || allowedThisOpen}
            rating={rating}
            onPick={onSendGif}
          />
        ) : (
          <StickerTab
            space={space}
            onPick={(sticker) => {
              onClose?.({ focus: "trigger" });
              return onSendSticker?.(sticker);
            }}
          />
        )}
      </div>
      {tab === "gif" && (
        <div
          data-scope="expression-picker"
          data-part="attribution"
          className="hub-has-scope hub-scope-expression-picker hub-has-part hub-part-attribution"
        >
          <img className="hub-giphy-mark" src={giphyBadge} alt={text.gif.attribution} />
        </div>
      )}
      <GifPrivacyDialog
        open={privacyOpen}
        onCancel={() => {
          setPrivacyOpen(false);
          setTab(tabAfterGifCancel(tab));
        }}
        onContinue={(remember) => {
          if (remember) confirmPicker();
          setAllowedThisOpen(true);
          setTab("gif");
          setPrivacyOpen(false);
        }}
      />
    </div>
  );
}

function GifPrivacyDialog({
  open,
  onCancel,
  onContinue,
}: {
  open: boolean;
  onCancel(): void;
  onContinue(remember: boolean): void;
}) {
  const { messages } = useI18n();
  const text = messages.expressions;
  const [remember, setRemember] = useState(false);
  return (
    <HubDialog
      open={open}
      onClose={onCancel}
      title={text.gif.privacy.title}
      description={text.gif.privacy.body}
      closeLabel={messages.common.close}
      size="sm"
      titleWrap
      footer={
        <>
          <HubButton type="button" variant="secondary" onClick={onCancel}>
            {text.gif.privacy.cancel}
          </HubButton>
          <HubButton type="button" variant="primary" onClick={() => onContinue(remember)}>
            {text.gif.privacy.continue}
          </HubButton>
        </>
      }
    >
      <HubCheckbox
        checked={remember}
        onCheckedChange={setRemember}
        label={text.gif.privacy.remember}
      />
    </HubDialog>
  );
}

/** The phone's expressions sheet: the same tabs in the existing sheet chrome. */
function MobileExpressionSheet({
  onClose,
  onPickEmoji,
  onSendGif,
  onSendSticker,
  space,
  initialTab,
}: {
  onClose(): void;
  onPickEmoji(emoji: string): void;
  onSendGif?(gif: PickedGif): void | Promise<void>;
  onSendSticker?(sticker: PickedSticker): void | Promise<void>;
  space?: StickerSpaceContext;
  initialTab?: ExpressionTab;
}) {
  const { messages } = useI18n();
  const root = useLayerRoot("modal");
  const surface = useRef<HTMLDivElement>(null);
  const picked = useRef(false);
  const drag = useRef<{ y: number; delta: number } | null>(null);
  const id = useId();
  const input = useRef(
    document.querySelector<HTMLTextAreaElement>('form[data-scope="composer"] textarea'),
  );
  useLayer(true, {
    kind: "sheet",
    modal: true,
    element: () => surface.current,
    onDismiss: onClose,
    returnFocus: () => !picked.current || input.current === null,
  });
  useEffect(() => {
    (document.activeElement instanceof HTMLElement ? document.activeElement : null)?.blur();
    const element = surface.current;
    element?.focus({ preventScroll: true });
    if (element === null || mobileReducedMotion()) return undefined;
    const morph = playMorph(element, element.getBoundingClientRect());
    return () => morph?.cancel();
  }, []);
  const content = (
    <div className="mobile-emoji-overlay" data-mobile-layer="sheet">
      <button
        type="button"
        tabIndex={-1}
        className="mobile-emoji-scrim"
        aria-label={messages.common.close}
        onClick={onClose}
      />
      <div
        ref={surface}
        id={id}
        role="dialog"
        aria-modal="true"
        aria-label={messages.expressions.pickerLabel}
        tabIndex={-1}
        className="mobile-emoji-sheet mobile-expression-sheet"
      >
        <button
          type="button"
          className="mobile-emoji-grabber"
          aria-label={messages.common.close}
          onClick={(event) => {
            if (event.detail === 0) onClose();
          }}
          onPointerDown={(event) => {
            if (event.button !== 0) return;
            event.currentTarget.setPointerCapture(event.pointerId);
            drag.current = { y: event.clientY, delta: 0 };
          }}
          onPointerMove={(event) => {
            if (!drag.current || !surface.current) return;
            drag.current.delta = Math.max(0, event.clientY - drag.current.y);
            surface.current.style.transform = `translateY(${drag.current.delta}px)`;
          }}
          onPointerUp={() => {
            const delta = drag.current?.delta ?? 0;
            drag.current = null;
            if (delta > 80) onClose();
            else if (surface.current) {
              surface.current.style.transform = "";
              if (!mobileReducedMotion())
                surface.current.animate(
                  [
                    { transform: `translateY(${delta}px)` },
                    { transform: "translateY(0)" },
                  ],
                  { duration: 140, easing: "ease-out" },
                );
            }
          }}
          onPointerCancel={() => {
            drag.current = null;
            if (surface.current) surface.current.style.transform = "";
          }}
        >
          <span aria-hidden="true" />
        </button>
        <ExpressionPickerBody
          onPickEmoji={(emoji) => {
            mobileHaptic("toggle");
            picked.current = true;
            onClose();
            onPickEmoji(emoji);
            requestAnimationFrame(() => {
              if (input.current?.isConnected) input.current.focus({ preventScroll: true });
            });
          }}
          onSendGif={onSendGif}
          onSendSticker={onSendSticker}
          space={space}
          onClose={onClose}
          initialTab={initialTab}
        />
      </div>
    </div>
  );
  return root ? createPortal(content, root) : content;
}
