import { anatomyProps } from "../../shared/ui/anatomy";
import { FloatingPortal } from "@floating-ui/react";
import { Search, TriangleAlert } from "lucide-react";
import {
  forwardRef,
  useEffect,
  useId,
  useImperativeHandle,
  useLayoutEffect,
  useRef,
  useState,
  type FocusEvent,
  type KeyboardEvent,
} from "react";

import { useI18n } from "../../i18n/I18nProvider";
import { isImeKey } from "../../shared/ui/composite/sendMorphModel";
import { useHubFloating } from "../../shared/ui/overlay/useHubFloating";
import { useLayerRoot } from "../../shared/ui/overlay/useLayerRoot";
import { HubSearchField } from "../../shared/ui/primitive/HubSearchField";
import { MobileHeaderSearch } from "../../mobile/MobileHeaderSearch";
import { useContextColumn } from "../../app/shell/RegionSlots";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";

import {
  scopedSearchFieldDismissesOnBlur,
  validateScopedSearchQuery,
  type ScopedSearchQueryRejectionReason,
} from "./scopedSearchModel";
import { scopedSearchStore, searchScopedChannelMessages, useScopedSearchQuery } from "./scopedSearchQuery";

/** How long a rejected query's message stays before it goes on its own (decision 2026-10-03). */
export const REJECTION_SHOWN_MS = 4000;

export interface ScopedChannelSearchFieldHandle {
  /** Opens the field (if closed) and focuses it: Ctrl+F, Escape from the results. */
  focus(): void;
}

export interface ScopedChannelSearchFieldProps {
  spaceId: string;
  channelId: string;
  channelName: string;
  open: boolean;
  onOpenChange(open: boolean): void;
  /** A valid query was submitted: the results panel opens. */
  onSubmitted(): void;
  /** Down from the field: focus moves into the results. */
  onEnterResults(): void;
}

/**
 * The stage header's channel search (design-system 10.2.1, M2): the Search
 * button morphs into a `HubSearchField` in place, overlaying the header's
 * middle items without pushing them (the skins place it; where a concept
 * mockup shows the field at rest, the closed button already wears the
 * field's shape and placeholder). Enter submits -- the search runs on the
 * backend, never live -- and a rejected query says why in the field's
 * reserved message line, leaving the results panel as it was. Escape
 * clears, then closes the field (clearing the search) and returns focus to
 * the button; Down enters the results. The rejection shows under the field
 * in the tooltip layer, above the header's neighbours, and goes after
 * `REJECTION_SHOWN_MS`, when focus leaves the field, or as the query
 * changes; the field's own status line, which the input names, is visually
 * hidden and takes no box.
 */
export const ScopedChannelSearchField = forwardRef<ScopedChannelSearchFieldHandle, ScopedChannelSearchFieldProps>(
  function ScopedChannelSearchField(
    { spaceId, channelId, channelName, open, onOpenChange, onSubmitted, onEnterResults },
    ref,
  ) {
    const { messages } = useI18n();
    const text = messages.scopedSpaces;
    const contextColumn = useContextColumn();
    const entry = useScopedSearchQuery(spaceId, channelId);
    const [value, setValue] = useState("");
    const [rejection, setRejection] = useState<ScopedSearchQueryRejectionReason | null>(null);
    const rootRef = useRef<HTMLDivElement>(null);
    const triggerRef = useRef<HTMLButtonElement>(null);
    const focusOnOpen = useRef(false);
    const revealFrame = useRef(0);
    useEffect(() => () => { if (revealFrame.current) cancelAnimationFrame(revealFrame.current); }, [spaceId, channelId]);
    const fieldId = useId();
    const messageId = useId();
    const fieldRef = useRef<HTMLDivElement>(null);
    const layerRoot = useLayerRoot("tooltip");
    const showing = open && rejection !== null;
    const floating = useHubFloating("tooltip", {
      open: showing,
      onOpenChange: (next) => {
        if (!next) setRejection(null);
      },
      placement: "bottom-start",
    });

    useLayoutEffect(() => {
      floating.refs.setReference(fieldRef.current);
    }, [floating.refs, open]);

    useEffect(() => {
      if (rejection === null) return undefined;
      const timer = window.setTimeout(() => setRejection(null), REJECTION_SHOWN_MS);
      return () => window.clearTimeout(timer);
    }, [rejection]);

    useImperativeHandle(
      ref,
      () => ({
        focus() {
          if (open) {
            inputOf(rootRef.current)?.focus();
            return;
          }
          focusOnOpen.current = true;
          onOpenChange(true);
        },
      }),
      [onOpenChange, open],
    );

    const focusOnClose = useRef(false);
    useLayoutEffect(() => {
      if (open && focusOnOpen.current) {
        focusOnOpen.current = false;
        inputOf(rootRef.current)?.focus();
      } else if (!open && focusOnClose.current) {
        focusOnClose.current = false;
        triggerRef.current?.focus();
      }
    }, [open]);

    function submit(raw: string) {
      const validation = validateScopedSearchQuery(raw);
      if (!validation.ok) {
        setRejection(validation.reason);
        return;
      }
      setRejection(null);
      onSubmitted();
      if (isMobileRuntime()) {
        inputOf(rootRef.current)?.blur();
        // Complete the IME Enter dispatch before moving focus into a modal drawer.
        if (revealFrame.current) cancelAnimationFrame(revealFrame.current);
        revealFrame.current = requestAnimationFrame(() => { revealFrame.current = 0; contextColumn.reveal(); });
      }
      void searchScopedChannelMessages(scopedSearchStore, spaceId, channelId, raw);
    }

    function close() {
      setValue("");
      setRejection(null);
      focusOnClose.current = true;
      onOpenChange(false);
    }

    /**
     * Focus leaving an untouched field (empty, no results open) dismisses it without pulling
     * focus back to the trigger; see `scopedSearchFieldDismissesOnBlur`.
     */
    function dismiss() {
      setValue("");
      setRejection(null);
      onOpenChange(false);
    }

    function handleKeyDownCapture(event: KeyboardEvent<HTMLDivElement>) {
      if (isImeKey(event.nativeEvent)) return;
      if (isMobileRuntime() && event.key === "Enter") {
        event.preventDefault();
        event.stopPropagation();
        submit(value);
        return;
      }
      if (event.key === "Escape" && value.length === 0) {
        event.preventDefault();
        event.stopPropagation();
        close();
      } else if (event.key === "ArrowDown") {
        event.preventDefault();
        onEnterResults();
      }
    }

    return (
      <MobileHeaderSearch open={open} onClose={close}>
      <div
        ref={rootRef}
        data-scope="space-search-field"
        data-part="root"
        data-state={open ? "open" : "closed"}
        onKeyDownCapture={open ? handleKeyDownCapture : undefined}
        onBlurCapture={(event: FocusEvent<HTMLDivElement>) => {
          const next = event.relatedTarget instanceof Element ? event.relatedTarget : null;
          const focusInField = next !== null && event.currentTarget.contains(next);
          if (focusInField) return;
          setRejection(null);
          const dismisses = scopedSearchFieldDismissesOnBlur({
            open,
            value,
            resultsOpen: entry !== null,
            focusInField,
            focusInResults: next?.closest('[data-scope="space-search"], [data-scope="space-search-result"]') != null,
          });
          if (dismisses) dismiss();
        }} className="hub-has-scope hub-scope-space-search-field hub-has-part hub-part-root"
      >
        {open ? (
          <div ref={fieldRef} data-scope="space-search-field" data-part="field"
            style={isMobileRuntime() ? { position: "static", translate: "none", transform: "none", inset: "auto", margin: 0 } : undefined}
            className="hub-has-scope hub-scope-space-search-field hub-has-part hub-part-field">
            <HubSearchField
              id={fieldId}
              value={value}
              onValueChange={(next) => {
                setValue(next);
                if (rejection !== null) setRejection(null);
              }}
              onSubmit={submit}
              submitMode="enter"
              busy={entry?.status === "loading"}
              clearLabel={text.searchClear}
              placeholder={text.searchQueryPlaceholder(channelName)}
              label={text.searchQueryPlaceholder(channelName)}
              aria-describedby={messageId}
              aria-invalid={rejection !== null || undefined}
            />
            <span id={messageId} className="hub-visually-hidden" role="status">
              {rejection === null ? "" : text.searchQueryRejectionMessage(rejection)}
            </span>
            {floating.mounted && rejection !== null && (
              <FloatingPortal root={layerRoot}>
                <div {...anatomyProps("div", {
...(floating.positionerProps),
"data-scope": "tooltip",
"data-part": "positioner"
})}>
                  <div
                    aria-hidden="true"
                    data-scope="tooltip"
                    data-part="content"
                    data-kind="error"
                    data-status={floating.status}
                    data-side={floating.side} className="hub-has-scope hub-scope-tooltip hub-has-part hub-part-content"
                  >
                    <TriangleAlert aria-hidden="true" size={14} />
                    <span data-scope="tooltip" data-part="label" className="hub-has-scope hub-scope-tooltip hub-has-part hub-part-label">
                      {text.searchQueryRejectionMessage(rejection)}
                    </span>
                  </div>
                </div>
              </FloatingPortal>
            )}
          </div>
        ) : (
          <button
            ref={triggerRef}
            type="button"
            data-scope="space-search-field"
            data-part="trigger"
            aria-expanded={false}
            aria-label={text.searchOpen}
            aria-keyshortcuts="Control+F"
            onClick={() => {
              focusOnOpen.current = true;
              onOpenChange(true);
            }} className="hub-has-scope hub-scope-space-search-field hub-has-part hub-part-trigger"
          >
            <Search aria-hidden="true" size={16} data-scope="space-search-field" data-part="icon" className="hub-has-scope hub-scope-space-search-field hub-has-part hub-part-icon" />
            <span data-scope="space-search-field" data-part="placeholder" aria-hidden="true" className="hub-has-scope hub-scope-space-search-field hub-has-part hub-part-placeholder">
              {text.searchQueryPlaceholder(channelName)}
            </span>
          </button>
        )}
      </div>
      </MobileHeaderSearch>
    );
  },
);

function inputOf(root: HTMLElement | null): HTMLInputElement | null {
  return root?.querySelector<HTMLInputElement>("input") ?? null;
}
