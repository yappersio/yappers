import { Search } from "lucide-react";
import {
  forwardRef,
  useId,
  useImperativeHandle,
  useLayoutEffect,
  useRef,
  useState,
  type KeyboardEvent,
} from "react";

import { useI18n } from "../../i18n/I18nProvider";
import { HubSearchField } from "../../shared/ui/primitive/HubSearchField";

import { validateScopedSearchQuery, type ScopedSearchQueryRejectionReason } from "./scopedSearchModel";
import { scopedSearchStore, searchScopedChannelMessages, useScopedSearchQuery } from "./scopedSearchQuery";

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
 * the button; Down enters the results.
 */
export const ScopedChannelSearchField = forwardRef<ScopedChannelSearchFieldHandle, ScopedChannelSearchFieldProps>(
  function ScopedChannelSearchField(
    { spaceId, channelId, channelName, open, onOpenChange, onSubmitted, onEnterResults },
    ref,
  ) {
    const { messages } = useI18n();
    const text = messages.scopedSpaces;
    const entry = useScopedSearchQuery(spaceId, channelId);
    const [value, setValue] = useState("");
    const [rejection, setRejection] = useState<ScopedSearchQueryRejectionReason | null>(null);
    const rootRef = useRef<HTMLDivElement>(null);
    const triggerRef = useRef<HTMLButtonElement>(null);
    const focusOnOpen = useRef(false);
    const fieldId = useId();
    const messageId = useId();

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
      void searchScopedChannelMessages(scopedSearchStore, spaceId, channelId, raw);
    }

    function close() {
      setValue("");
      setRejection(null);
      focusOnClose.current = true;
      onOpenChange(false);
    }

    function handleKeyDownCapture(event: KeyboardEvent<HTMLDivElement>) {
      if (event.nativeEvent.isComposing) return;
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
      <div
        ref={rootRef}
        data-scope="space-search-field"
        data-part="root"
        data-state={open ? "open" : "closed"}
        onKeyDownCapture={open ? handleKeyDownCapture : undefined}
      >
        {open ? (
          <div data-scope="space-search-field" data-part="field">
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
            <span id={messageId} data-scope="space-search-field" data-part="message" data-type="caption" role="status">
              {rejection === null ? "" : text.searchQueryRejectionMessage(rejection)}
            </span>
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
            }}
          >
            <Search aria-hidden="true" size={16} data-scope="space-search-field" data-part="icon" />
            <span data-scope="space-search-field" data-part="placeholder" aria-hidden="true">
              {text.searchQueryPlaceholder(channelName)}
            </span>
          </button>
        )}
      </div>
    );
  },
);

function inputOf(root: HTMLElement | null): HTMLInputElement | null {
  return root?.querySelector<HTMLInputElement>("input") ?? null;
}
