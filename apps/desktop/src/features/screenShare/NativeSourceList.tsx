// The app's own source picker (Windows native capture, owner 2026-11-21): the screens or the
// windows the host lists, each as a card with its thumbnail, in the Go Live modal's card look.
// The list is read again every `REFRESH_MS` while it shows, so a window opened meanwhile appears
// and the thumbnails stay current; a chosen source that is gone from the list is let go.

import { useEffect, useState } from "react";

import { listNativeSources, type NativeSource } from "../../bridge/screenShareBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { HubChoiceCards } from "../../shared/ui/primitive/HubChoiceCards";
import { HubLoading } from "../../shared/ui/primitive/HubLoading";

/** How often the open list is read again. */
export const REFRESH_MS = 2_000;

export interface NativeSourceListViewProps {
  surface: "monitor" | "window";
  /** `null` while the first list is read. */
  sources: readonly NativeSource[] | null;
  value: string | null;
  disabled?: boolean;
  onChange(id: string): void;
}

/** The list itself, presentational. */
export function NativeSourceListView({
  surface,
  sources,
  value,
  disabled = false,
  onChange,
}: NativeSourceListViewProps) {
  const { messages } = useI18n();
  const text = messages.screenShare;
  const legend = surface === "window" ? text.chooseWindow : text.chooseScreen;
  if (sources === null) {
    return (
      <div data-scope="native-sources" data-part="loading"
        className="hub-has-scope hub-scope-native-sources hub-has-part hub-part-loading"
      >
        <HubLoading size="panel" label={legend} />
      </div>
    );
  }
  if (sources.length === 0) {
    return (
      <p data-scope="native-sources" data-part="empty"
        className="hub-has-scope hub-scope-native-sources hub-has-part hub-part-empty"
      >
        {surface === "window" ? text.noWindows : text.noScreens}
      </p>
    );
  }
  return (
    <div data-scope="native-sources" data-part="root"
      className="hub-has-scope hub-scope-native-sources hub-has-part hub-part-root"
    >
      <HubChoiceCards
        legend={legend}
        debounceMs={0}
        disabled={disabled}
        value={value}
        onValueChange={onChange}
        options={sources.map((source) => ({
          value: source.id,
          label:
            source.surface === "monitor" ? (
              text.screenNumber(source.number ?? 1)
            ) : (
              <span data-scope="native-sources" data-part="title" title={source.title}
                className="hub-has-scope hub-scope-native-sources hub-has-part hub-part-title"
              >
                {source.title}
              </span>
            ),
          description: source.minimized
            ? text.sourceMinimized
            : text.sourceSize(source.width, source.height),
          preview:
            source.thumbnail === null ? (
              <span data-scope="native-sources" data-part="blank" aria-hidden="true"
                className="hub-has-scope hub-scope-native-sources hub-has-part hub-part-blank"
              />
            ) : (
              <img
                data-scope="native-sources"
                data-part="thumbnail"
                className="hub-has-scope hub-scope-native-sources hub-has-part hub-part-thumbnail"
                src={source.thumbnail}
                alt=""
                draggable={false}
              />
            ),
        }))}
      />
    </div>
  );
}

/** Reads the host's sources of `surface` now and every `REFRESH_MS` while `active`. */
export function useNativeSources(
  surface: "monitor" | "window",
  active: boolean,
): readonly NativeSource[] | null {
  const [sources, setSources] = useState<readonly NativeSource[] | null>(null);
  useEffect(() => {
    if (!active) return;
    let stopped = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    setSources(null);
    const read = async () => {
      try {
        const next = await listNativeSources(surface);
        if (!stopped) setSources(next);
      } catch {
        if (!stopped) setSources((before) => before ?? []);
      }
      if (!stopped) timer = setTimeout(() => void read(), REFRESH_MS);
    };
    void read();
    return () => {
      stopped = true;
      clearTimeout(timer);
    };
  }, [surface, active]);
  return sources;
}

/** The chosen id while the list still has it, else `null`. */
export function stillListed(sources: readonly NativeSource[] | null, id: string | null): string | null {
  if (id === null || sources === null) return id;
  return sources.some((source) => source.id === id) ? id : null;
}

export interface NativeSourceListProps {
  surface: "monitor" | "window";
  active: boolean;
  value: string | null;
  disabled?: boolean;
  onChange(id: string | null): void;
}

/** The list, reading the host's sources while `active`. */
export function NativeSourceList({ surface, active, value, disabled, onChange }: NativeSourceListProps) {
  const sources = useNativeSources(surface, active);
  const kept = stillListed(sources, value);
  useEffect(() => {
    if (kept !== value) onChange(kept);
  }, [kept, value, onChange]);
  return (
    <NativeSourceListView
      surface={surface}
      sources={sources}
      value={kept}
      disabled={disabled}
      onChange={onChange}
    />
  );
}
