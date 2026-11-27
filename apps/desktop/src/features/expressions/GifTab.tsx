import { useEffect, useRef, useState, type KeyboardEvent } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubSearchField } from "../../shared/ui/primitive/HubSearchField";
import { HubSkeleton } from "../../shared/ui/primitive/HubSkeleton";
import type { GifPage, GifResult } from "./gifProvider";
import { defaultGifProvider } from "./gifProviderRegistry";
import type { PickedGif } from "./ExpressionPicker";

type View =
  | { kind: "loading" }
  | { kind: "ready"; items: GifResult[]; nextOffset: number | null }
  | { kind: "empty" }
  | { kind: "offline" }
  | { kind: "unavailable" }
  | { kind: "rateLimited"; retryAtMs: number };

const SEARCH_DEBOUNCE_MS = 350;
const provider = defaultGifProvider();

/**
 * The GIF tab: one trending call on opening, a search after two characters
 * and 350 ms, one request at a time, and "Load more" instead of infinite
 * scroll. It is mounted only when a key is saved, and no request is made
 * before the privacy gate's Continue; nothing here reads or stores the key.
 */
export function GifTab({
  confirmed,
  rating,
  onPick,
}: {
  confirmed: boolean;
  /** The rating every request sends; `null` while it is read, so nothing is requested. */
  rating: string | null;
  onPick?(gif: PickedGif): void | Promise<void>;
}) {
  const { locale, messages } = useI18n();
  const text = messages.expressions;
  const [query, setQuery] = useState("");
  const [search, setSearch] = useState("");
  const [view, setView] = useState<View>({ kind: "loading" });
  const [failed, setFailed] = useState<ReadonlySet<string>>(new Set());
  const [reducedMotion, setReducedMotion] = useState(false);
  const generation = useRef(0);
  const grid = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    const timer = window.setTimeout(() => setSearch(query.trim()), SEARCH_DEBOUNCE_MS);
    return () => window.clearTimeout(timer);
  }, [query]);

  useEffect(() => {
    const query = window.matchMedia("(prefers-reduced-motion: reduce)");
    const update = () => setReducedMotion(query.matches);
    update();
    query.addEventListener("change", update);
    return () => query.removeEventListener("change", update);
  }, []);

  const load = (offset: number, append: boolean) => {
    if (!confirmed || rating === null) return;
    const run = ++generation.current;
    if (!append) setView({ kind: "loading" });
    const request = {
      query: [...search].length >= provider.minQuery ? search : "",
      offset,
      rating,
      locale,
    };
    const page = request.query === ""
      ? provider.trending(request)
      : provider.search(request);
    void page
      .then((answer: GifPage) => {
        if (run !== generation.current) return;
        if (answer.state === "ready") {
          setView((current) => ({
            kind: "ready",
            items: append && current.kind === "ready"
              ? [...current.items, ...answer.items]
              : answer.items,
            nextOffset: answer.nextOffset,
          }));
        } else if (answer.state === "rateLimited") {
          setView({ kind: "rateLimited", retryAtMs: answer.retryAtMs });
        } else {
          setView({ kind: answer.state });
        }
      })
      .catch(() => {
        if (run === generation.current) setView({ kind: "offline" });
      });
  };

  useEffect(() => {
    if (!confirmed || rating === null) return;
    load(0, false);
    return () => {
      generation.current += 1;
    };
    // The search change is the one reload trigger; the callbacks read the
    // current locale and rating from this render.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [confirmed, search, locale, rating]);

  const retry = () => {
    if (view.kind === "rateLimited" && Date.now() < view.retryAtMs) return;
    load(0, false);
  };
  const loadMore = () => {
    if (view.kind === "ready" && view.nextOffset !== null) load(view.nextOffset, true);
  };
  const fail = (id: string) => setFailed((current) => new Set([...current, id]));

  const columns = () => grid.current === null ? 3
    : window.matchMedia("(max-width: 640px)").matches ? 2 : 3;
  const move = (event: KeyboardEvent<HTMLButtonElement>, index: number) => {
    const buttons = [...(grid.current?.querySelectorAll<HTMLButtonElement>("[data-gif-tile]") ?? [])];
    if (buttons.length === 0) return;
    const step = columns();
    let next = index;
    if (event.key === "ArrowRight") next = Math.min(buttons.length - 1, index + 1);
    else if (event.key === "ArrowLeft") next = Math.max(0, index - 1);
    else if (event.key === "ArrowDown") next = Math.min(buttons.length - 1, index + step);
    else if (event.key === "ArrowUp") next = Math.max(0, index - step);
    else if (event.key === "Home") next = 0;
    else if (event.key === "End") next = buttons.length - 1;
    else return;
    event.preventDefault();
    buttons[next]?.focus();
  };

  return (
    <div
      data-scope="expression-picker"
      data-part="gif"
      className="hub-has-scope hub-scope-expression-picker hub-has-part hub-part-gif"
    >
      <HubSearchField
        value={query}
        onValueChange={setQuery}
        clearLabel={messages.composer.emojiClearSearch}
        label={text.gif.search}
        placeholder={text.gif.search}
        busy={view.kind === "loading"}
      />
      <span
        data-scope="expression-picker"
        data-part="gif-status"
        role="status"
        aria-live="polite"
        className="hub-visually-hidden"
      >
        {view.kind === "ready" ? text.gif.results(view.items.length)
          : view.kind === "loading" ? text.gif.loading
          : view.kind === "empty" ? text.gif.none
          : view.kind === "offline" ? text.gif.offline
          : view.kind === "rateLimited" ? text.gif.rateLimited
          : text.gif.unavailable}
      </span>
      {view.kind === "loading" ? (
        <div
          data-part="gif-grid"
          data-scope="expression-picker"
          aria-hidden="true"
          className="hub-scope-expression-picker hub-has-scope hub-part-gif-grid"
        >
          {Array.from({ length: 9 }, (_, index) => (
            <HubSkeleton key={index} shape="rect" />
          ))}
        </div>
      ) : view.kind === "ready" ? (
        <>
          <div
            ref={grid}
            data-scope="expression-picker"
            data-part="gif-grid"
            role="grid"
            aria-label={text.gif.trending}
            aria-rowcount={Math.ceil(view.items.length / 3)}
            aria-colcount={3}
            className="hub-has-scope hub-scope-expression-picker hub-has-part hub-part-gif-grid"
          >
            {view.items.map((gif, index) => {
              const source = provider.previewUrl(gif, reducedMotion)
                ?? provider.toUrl(gif, reducedMotion ? "still" : "animated");
              return (
                <button
                  key={gif.id}
                  type="button"
                  data-gif-tile=""
                  role="gridcell"
                  aria-label={`${gif.title === "" ? text.gif.title : gif.title}, GIF`}
                  className="hub-has-scope hub-scope-expression-picker hub-has-part hub-part-gif-tile"
                  onClick={() => void onPick?.({
                    id: gif.id,
                    title: gif.title,
                    animatedUrl: gif.animatedUrl,
                    stillUrl: gif.stillUrl,
                    width: gif.width,
                    height: gif.height,
                  })}
                  onKeyDown={(event) => move(event, index)}
                >
                  {failed.has(gif.id) ? (
                    <span data-part="gif-broken" className="hub-has-part hub-part-gif-broken">
                      {text.gif.invalid}
                    </span>
                  ) : (
                    <img
                      src={source}
                      alt=""
                      loading="lazy"
                      decoding="async"
                      referrerPolicy="no-referrer"
                      draggable={false}
                      onError={() => fail(gif.id)}
                      onLoad={(event) => {
                        const image = event.currentTarget;
                        if (image.naturalWidth > 800 || image.naturalHeight > 800
                          || image.naturalWidth * image.naturalHeight > 4_000_000) fail(gif.id);
                      }}
                    />
                  )}
                </button>
              );
            })}
          </div>
          {view.nextOffset !== null && (
            <HubButton type="button" variant="secondary" size="sm" onClick={loadMore}>
              {text.gif.loadMore}
            </HubButton>
          )}
        </>
      ) : (
        <div
          data-scope="expression-picker"
          data-part="gif-note"
          className="hub-has-scope hub-scope-expression-picker hub-has-part hub-part-gif-note"
        >
          <p>
            {view.kind === "empty" ? text.gif.none
              : view.kind === "offline" ? text.gif.offline
              : view.kind === "rateLimited" ? text.gif.rateLimited
              : text.gif.unavailable}
          </p>
          {(view.kind === "offline" || view.kind === "rateLimited") && (
            <HubButton
              type="button"
              variant="secondary"
              size="sm"
              disabled={view.kind === "rateLimited" && Date.now() < view.retryAtMs}
              onClick={retry}
            >
              {text.gif.retry}
            </HubButton>
          )}
        </div>
      )}
    </div>
  );
}
