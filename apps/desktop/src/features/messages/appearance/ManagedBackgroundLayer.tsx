import { useCallback, useEffect, useMemo, useRef, useState, type CSSProperties } from "react";

import { useI18n } from "../../../i18n/I18nProvider";
import { promoteForGesture } from "../../../shared/ui/motion/promote";
import { bake, effects } from "../../../shared/ui/portal/effectsClient";
import { HubButton } from "../../../shared/ui/primitive/HubButton";
import type { AppearanceBackground } from "../../../state/layout/appearanceSchema";
import { UI_LAYOUT_MAX_BLUR } from "../../../state/layout/limits";
import {
  useBackgroundPreviewRegistration,
  type BackgroundPreviewHandle,
} from "./appearancePresentation";
import { readManagedBackground } from "./managedBackgroundAssets";

type ManagedImage = Extract<AppearanceBackground, { kind: "managed-image" }>;

/** The preview hooks, plus re-applying what is on screen after a bake lands. */
type BakedPreviewHandle = BackgroundPreviewHandle & { refresh(): void };

type SourceState =
  | { status: "idle" | "loading" | "missing" | "corrupt" }
  | { status: "ready"; blob: Blob };

/** The Blur slider's baked levels: none, a third, two thirds and all of its range (design-system 10.9). */
const BLUR_LEVELS = [0, UI_LAYOUT_MAX_BLUR / 3, (UI_LAYOUT_MAX_BLUR * 2) / 3, UI_LAYOUT_MAX_BLUR];

/** The largest blur a bake draws at full size; wider radii downscale first (the recipe's `downscale`). */
const BLUR_PER_DOWNSCALE = 6;
const MAX_DOWNSCALE = 8;

/**
 * A chat window's imported background image (design-system 10.9), behind its
 * chat inside the window's surface. The picture never carries a live
 * `filter: blur()` (5.1): the effects worker bakes the committed radius,
 * and while the appearance inspector is open it also bakes four levels the
 * Blur slider crossfades by opacity (at idle, released when the inspector
 * closes); on release the exact radius is baked and replaces them. Bakes
 * run one at a time from one decoded picture, the newest value replacing a
 * waiting one; a bake that fails or hangs shows the picture unblurred.
 * Position, dim and tint preview through CSS variables.
 */
export function ManagedBackgroundLayer({
  accountId,
  background,
  onRemove,
  removeDisabled = false,
}: {
  accountId: string;
  background: AppearanceBackground;
  onRemove(): void;
  removeDisabled?: boolean;
}) {
  const { messages } = useI18n();
  const text = messages.messages;
  const image = background.kind === "managed-image" ? background : null;
  const source = useManagedBackgroundSource(accountId, image?.assetId ?? null);

  if (image === null || source.status === "idle") return null;
  if (source.status === "loading") {
    return (
      <div
        data-scope="messages-background"
        data-part="root"
        data-state="loading"
        aria-hidden="true"
        className="hub-has-scope hub-scope-messages-background hub-has-part hub-part-root"
      />
    );
  }
  if (source.status !== "ready") {
    return (
      <div data-scope="messages-background" data-part="unavailable" role="status"
        className="hub-has-scope hub-scope-messages-background hub-has-part hub-part-unavailable"
      >
        <span data-type="caption">{text.appearanceBackgroundUnavailable}</span>
        <HubButton
          type="button"
          variant="secondary"
          size="sm"
          disabled={removeDisabled}
          onClick={onRemove}
        >
          {text.appearanceRemoveBackground}
        </HubButton>
      </div>
    );
  }
  return <BakedBackground image={image} blob={source.blob} />;
}

function BakedBackground({ image, blob }: { image: ManagedImage; blob: Blob }) {
  const rootRef = useRef<HTMLDivElement>(null);
  const [exact, setExact] = useState<{ blur: number; url: string } | null>(null);
  const [levels, setLevels] = useState<readonly string[] | null>(null);
  // The latest render's facts, for the preview hooks (they run outside renders).
  const latest = useRef({ image, blob, exact, levels });
  latest.current = { image, blob, exact, levels };
  const previewing = useRef(false);
  const shownBlur = useRef(image.blur);
  const levelsRequested = useRef(false);
  const promotions = useRef(new Map<number, () => void>());
  const [queue] = useState(() => new BakeQueue());
  const source = useDecodedSource(blob);

  // The committed radius: baked once per value (a newer value replaces a
  // waiting bake); the previous picture stays until the new one is ready.
  useEffect(() => {
    let active = true;
    const blur = image.blur;
    const deliver = (url: string) => {
      if (active) setExact({ blur, url });
      else URL.revokeObjectURL(url);
    };
    queue.request("exact", async () => {
      if (!active) return;
      const url = await bakeWithin(bakeBlurUrl(source, blob, blur, image.fit, rootRef.current));
      // A bake that fails or hangs shows the picture unblurred rather than nothing.
      deliver(url ?? URL.createObjectURL(blob));
    });
    return () => {
      active = false;
    };
  }, [blob, image.blur, image.fit, queue, source]);

  // A picture's URL lives until the next one has replaced it on screen.
  useEffect(() => {
    if (exact === null) return undefined;
    const url = exact.url;
    return () => URL.revokeObjectURL(url);
  }, [exact]);

  // Levels belong to one picture and fit; they are revoked when replaced, released or unmounted.
  const levelsOwner = useRef({ blob, fit: image.fit });
  useEffect(() => {
    const owner = levelsOwner.current;
    if (owner.blob === blob && owner.fit === image.fit) return;
    levelsOwner.current = { blob, fit: image.fit };
    levelsRequested.current = false;
    queue.cancel("levels");
    setLevels(null);
  }, [blob, image.fit, queue]);
  useEffect(
    () => () => {
      for (const url of levels ?? []) URL.revokeObjectURL(url);
    },
    [levels],
  );

  const handle = useMemo<BakedPreviewHandle>(() => {
    /** Promotes the pictures a crossfade animates, and only those (at most two). */
    const promote = (indexes: readonly number[]) => {
      for (const [index, releaseLevel] of promotions.current) {
        if (indexes.includes(index)) continue;
        releaseLevel();
        promotions.current.delete(index);
      }
      for (const index of indexes) {
        if (promotions.current.has(index)) continue;
        const picture = rootRef.current?.querySelector<HTMLElement>(`[data-level="${index}"]`);
        if (picture !== null && picture !== undefined) {
          promotions.current.set(index, promoteForGesture(picture));
        }
      }
    };
    /** Shows the exact bake when it matches `blur`, else the two neighbouring levels crossfaded. */
    const show = (blur: number) => {
      const root = rootRef.current;
      if (root === null) return;
      shownBlur.current = blur;
      const { exact: baked, levels: ready } = latest.current;
      const useExact = ready === null || (baked !== null && Math.abs(baked.blur - blur) < 0.01);
      const mix = levelMix(blur);
      root.style.setProperty("--messages-background-exact", useExact ? "1" : "0");
      BLUR_LEVELS.forEach((_, index) => {
        const opacity = useExact ? 0 : index === mix.lower ? 1 : index === mix.lower + 1 ? mix.t : 0;
        root.style.setProperty(`--messages-background-level-${index}`, `${opacity}`);
      });
      promote(previewing.current && !useExact ? [mix.lower, mix.lower + 1] : []);
    };
    const restore = () => {
      previewing.current = false;
      const root = rootRef.current;
      root?.style.removeProperty("--messages-background-position");
      root?.style.removeProperty("--messages-background-dim");
      show(latest.current.image.blur);
    };
    return {
      prepare() {
        if (levelsRequested.current) return;
        levelsRequested.current = true;
        const { blob: picture, image: current } = latest.current;
        // The levels are for the slider, not the first paint: they bake when the page is idle.
        queue.request("levels", async () => {
          await idle();
          if (!levelsRequested.current || latest.current.blob !== picture) return;
          const urls: string[] = [];
          for (const blur of BLUR_LEVELS) {
            const url = await bakeWithin(
              bakeBlurUrl(source, picture, blur, current.fit, rootRef.current),
            );
            if (url === null) {
              for (const baked of urls) URL.revokeObjectURL(baked);
              // A later opening asks again; until then the exact bake answers alone.
              levelsRequested.current = false;
              return;
            }
            urls.push(url);
          }
          if (levelsRequested.current && latest.current.blob === picture) setLevels(urls);
          else for (const url of urls) URL.revokeObjectURL(url);
        });
      },
      preview(next) {
        const root = rootRef.current;
        if (root === null || next.kind !== "managed-image") return;
        previewing.current = true;
        root.style.setProperty(
          "--messages-background-position",
          `${next.positionX * 100}% ${next.positionY * 100}%`,
        );
        root.style.setProperty("--messages-background-dim", `${next.dim}`);
        show(next.blur);
      },
      restore,
      release() {
        restore();
        levelsRequested.current = false;
        queue.cancel("levels");
        setLevels(null);
      },
      refresh() {
        show(previewing.current ? shownBlur.current : latest.current.image.blur);
      },
    };
  }, [queue, source]);
  useBackgroundPreviewRegistration(handle);

  // A new bake, a new level set or a new committed radius re-applies what is on screen.
  useEffect(() => {
    handle.refresh();
  }, [exact, handle, image.blur, levels]);

  useEffect(
    () => () => {
      for (const releaseLevel of promotions.current.values()) releaseLevel();
      promotions.current.clear();
    },
    [],
  );

  const style = {
    "--messages-background-size": image.fit,
    "--messages-background-position-committed": `${image.positionX * 100}% ${image.positionY * 100}%`,
    "--messages-background-dim-committed": image.dim,
  } as CSSProperties;

  return (
    <div
      ref={rootRef}
      data-scope="messages-background"
      data-part="root"
      data-state={exact === null ? "loading" : "ready"}
      data-tint={image.tint}
      aria-hidden="true"
      style={style}
      className="hub-has-scope hub-scope-messages-background hub-has-part hub-part-root"
    >
      {exact !== null && (
        <div
          data-scope="messages-background"
          data-part="picture"
          data-level="exact"
          style={{ backgroundImage: `url("${exact.url}")` }}
          className="hub-has-scope hub-scope-messages-background hub-has-part hub-part-picture"
        />
      )}
      {levels?.map((url, index) => (
        <div
          key={url}
          data-scope="messages-background"
          data-part="picture"
          data-level={index}
          style={{ backgroundImage: `url("${url}")` }}
          className="hub-has-scope hub-scope-messages-background hub-has-part hub-part-picture"
        />
      ))}
      <div data-scope="messages-background" data-part="scrim"
        className="hub-has-scope hub-scope-messages-background hub-has-part hub-part-scrim"
      />
    </div>
  );
}

/**
 * One bake at a time for a layer. A newer request of the same kind replaces
 * one still waiting (the latest value wins), and the committed radius goes
 * before the slider's levels.
 */
class BakeQueue {
  #running = false;
  readonly #waiting = new Map<"exact" | "levels", () => Promise<void>>();

  request(kind: "exact" | "levels", job: () => Promise<void>): void {
    this.#waiting.set(kind, job);
    this.#pump();
  }

  cancel(kind: "exact" | "levels"): void {
    this.#waiting.delete(kind);
  }

  #pump(): void {
    if (this.#running) return;
    const kind = this.#waiting.has("exact") ? "exact" : this.#waiting.has("levels") ? "levels" : null;
    if (kind === null) return;
    const job = this.#waiting.get(kind)!;
    this.#waiting.delete(kind);
    this.#running = true;
    void job()
      .catch(() => undefined)
      .finally(() => {
        this.#running = false;
        this.#pump();
      });
  }
}

/** How long a bake may take before the layer stops waiting for it. */
const BAKE_TIMEOUT_MS = 8_000;

/**
 * A bake's URL, or null when it failed or took longer than the timeout (a
 * late result is revoked when it lands).
 */
async function bakeWithin(baking: Promise<string>): Promise<string | null> {
  let timer = 0;
  const timeout = new Promise<null>((resolve) => {
    timer = window.setTimeout(() => resolve(null), BAKE_TIMEOUT_MS);
  });
  const result = await Promise.race([baking.catch(() => null), timeout]);
  window.clearTimeout(timer);
  if (result === null) void baking.then((url) => URL.revokeObjectURL(url), () => undefined);
  return result;
}

/** Resolves when the page is idle (or soon, where idle callbacks are missing). */
function idle(): Promise<void> {
  return new Promise((resolve) => {
    if (typeof window.requestIdleCallback === "function") {
      window.requestIdleCallback(() => resolve(), { timeout: 1_000 });
    } else {
      window.setTimeout(resolve, 0);
    }
  });
}

interface SharedDecoded {
  bitmap: Promise<ImageBitmap>;
  users: number;
}

/**
 * One decoded picture per blob, shared by every pane that shows the same
 * image. Bakes copy it (`createImageBitmap` with a resize), so closing it
 * when the last pane lets go never pulls a picture from under another pane.
 */
const decodedSources = new Map<Blob, SharedDecoded>();

function acquireDecoded(blob: Blob): SharedDecoded {
  let entry = decodedSources.get(blob);
  if (entry === undefined) {
    entry = { bitmap: createImageBitmap(blob), users: 0 };
    decodedSources.set(blob, entry);
  }
  entry.users += 1;
  return entry;
}

function releaseDecoded(blob: Blob, entry: SharedDecoded): void {
  entry.users -= 1;
  if (entry.users > 0) return;
  decodedSources.delete(blob);
  void entry.bitmap.then((bitmap) => bitmap.close(), () => undefined);
}

/**
 * The picture decoded once for all its bakes and panes; released when the
 * last layer showing it goes. The acquisition is an effect, so a bake (also
 * an effect, declared after this one) never starts without its source.
 */
function useDecodedSource(blob: Blob): () => Promise<ImageBitmap> {
  const decoded = useRef<SharedDecoded | null>(null);
  useEffect(() => {
    const entry = acquireDecoded(blob);
    decoded.current = entry;
    return () => {
      if (decoded.current === entry) decoded.current = null;
      releaseDecoded(blob, entry);
    };
  }, [blob]);
  return useCallback(() => decoded.current?.bitmap ?? createImageBitmap(blob), [blob]);
}

interface SharedSource {
  users: number;
  promise: ReturnType<typeof readManagedBackground>;
}

/** One IndexedDB read and blob per asset, shared by every pane that shows it. */
const managedSources = new Map<string, SharedSource>();

function acquireSource(accountId: string, assetId: string): { key: string; entry: SharedSource } {
  const key = `${accountId}\u0000${assetId}`;
  let entry = managedSources.get(key);
  if (entry === undefined) {
    entry = { users: 0, promise: readManagedBackground(accountId, assetId) };
    managedSources.set(key, entry);
  }
  entry.users += 1;
  return { key, entry };
}

function releaseSource(key: string, entry: SharedSource): void {
  entry.users -= 1;
  if (entry.users === 0) managedSources.delete(key);
}

/** The two levels a radius falls between, and how far towards the upper one (0 to 1). */
export function levelMix(blur: number): { lower: number; t: number } {
  const step = UI_LAYOUT_MAX_BLUR / 3;
  const clamped = Math.min(Math.max(blur, 0), UI_LAYOUT_MAX_BLUR);
  const lower = Math.min(Math.floor(clamped / step), BLUR_LEVELS.length - 2);
  return { lower, t: Math.min(1, (clamped - lower * step) / step) };
}

/**
 * The picture blurred by `radius` display pixels, as an object URL: the
 * source itself for no blur, else a bake in the effects worker at about the
 * size it is shown (cover or contain in the layer's box, at the device's
 * pixel ratio), from a resized copy of the one decoded picture, encoded
 * once so the layer keeps plain CSS positioning.
 */
async function bakeBlurUrl(
  source: () => Promise<ImageBitmap>,
  blob: Blob,
  radius: number,
  fit: ManagedImage["fit"],
  box: HTMLElement | null,
): Promise<string> {
  if (radius <= 0) return URL.createObjectURL(blob);
  const decoded = await source();
  const dpr = window.devicePixelRatio || 1;
  const rect = box?.getBoundingClientRect();
  const boxWidth = rect === undefined || rect.width === 0 ? decoded.width : rect.width;
  const boxHeight = rect === undefined || rect.height === 0 ? decoded.height : rect.height;
  const shown =
    fit === "cover"
      ? Math.max(boxWidth / decoded.width, boxHeight / decoded.height)
      : Math.min(boxWidth / decoded.width, boxHeight / decoded.height);
  const scale = Math.min(1, shown * dpr);
  const width = Math.max(1, Math.round(decoded.width * scale));
  const height = Math.max(1, Math.round(decoded.height * scale));
  const copy = await createImageBitmap(decoded, {
    resizeWidth: width,
    resizeHeight: height,
    resizeQuality: "medium",
  });
  const devicePixels = radius * dpr;
  const downscale = Math.min(MAX_DOWNSCALE, Math.max(1, Math.round(devicePixels / BLUR_PER_DOWNSCALE)));
  const baked = await bake(
    { kind: "blur", width, height, downscale, radius: devicePixels / downscale, output: "full" },
    [copy],
  );
  return URL.createObjectURL(await effects.encode(baked));
}

function useManagedBackgroundSource(accountId: string, assetId: string | null): SourceState {
  const [state, setState] = useState<SourceState>({
    status: assetId === null ? "idle" : "loading",
  });

  useEffect(() => {
    let active = true;
    if (assetId === null) {
      setState({ status: "idle" });
      return () => undefined;
    }
    setState({ status: "loading" });
    const { key, entry } = acquireSource(accountId, assetId);
    void entry.promise.then((result) => {
      if (!active) return;
      setState(
        result.status === "ready"
          ? { status: "ready", blob: result.asset.main }
          : { status: result.status },
      );
    });
    return () => {
      active = false;
      releaseSource(key, entry);
    };
  }, [accountId, assetId]);

  return state;
}
