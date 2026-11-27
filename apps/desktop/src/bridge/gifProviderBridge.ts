import { invoke } from "@tauri-apps/api/core";

import { BridgeValidationError } from "./commandErrors";
import {
  array,
  assertBoolean,
  assertSafeCount,
  exactKeys,
  record,
} from "./scopedValidation";

/** One bounded GIF a provider returned. */
export interface GifBridgeResult {
  id: string;
  title: string;
  animatedUrl: string;
  stillUrl: string;
  width: number;
  height: number;
}

/** A page's outcome. `unavailable` also means no key is saved. */
export type GifBridgePage =
  | { state: "ready"; items: GifBridgeResult[]; nextOffset: number | null }
  | { state: "empty" }
  | { state: "offline" }
  | { state: "unavailable" }
  | { state: "rateLimited"; retryAtMs: number };

export interface GifBridgeQuery {
  provider: string;
  mode: "search" | "trending";
  query: string;
  offset: number;
  rating: string;
  locale: string;
}

export type GifKeyTestOutcome =
  | "ok"
  | "invalid"
  | "rateLimited"
  | "offline"
  | "unavailable";

const PROVIDER_ID = /^[a-z][a-z0-9-]{0,31}$/u;
const GIF_ID = /^[A-Za-z0-9]{1,64}$/u;
const OUTCOMES = ["ok", "invalid", "rateLimited", "offline", "unavailable"] as const;

function providerId(value: string): string {
  if (!PROVIDER_ID.test(value)) throw new BridgeValidationError("GIF provider id is invalid");
  return value;
}

function gifResult(value: unknown): GifBridgeResult {
  const context = "GIF result";
  const item = record(value, context);
  exactKeys(item, ["id", "title", "animatedUrl", "stillUrl", "width", "height"], context);
  if (typeof item.id !== "string" || !GIF_ID.test(item.id)) {
    throw new BridgeValidationError(`${context} id is invalid`);
  }
  if (typeof item.title !== "string" || item.title.length > 200) {
    throw new BridgeValidationError(`${context} title is invalid`);
  }
  const animatedUrl = item.animatedUrl;
  const stillUrl = item.stillUrl;
  if (typeof animatedUrl !== "string" || animatedUrl.length > 512) {
    throw new BridgeValidationError(`${context} animatedUrl is invalid`);
  }
  if (typeof stillUrl !== "string" || stillUrl.length > 512) {
    throw new BridgeValidationError(`${context} stillUrl is invalid`);
  }
  const width = item.width;
  const height = item.height;
  assertSafeCount(width, `${context} width`, 4_096);
  assertSafeCount(height, `${context} height`, 4_096);
  if (width === 0 || height === 0) {
    throw new BridgeValidationError(`${context} dimensions are invalid`);
  }
  return {
    id: item.id,
    title: item.title,
    animatedUrl,
    stillUrl,
    width,
    height,
  };
}

export function parseGifBridgePage(value: unknown): GifBridgePage {
  const context = "GIF page";
  const page = record(value, context);
  if (typeof page.state !== "string") throw new BridgeValidationError(`${context} state is invalid`);
  switch (page.state) {
    case "ready": {
      exactKeys(page, ["state", "items", "nextOffset"], context);
      const items = array(page.items, `${context} items`).map(gifResult);
      if (page.nextOffset !== null) {
        assertSafeCount(page.nextOffset, `${context} next offset`);
      }
      return {
        state: "ready",
        items,
        nextOffset: page.nextOffset === null ? null : page.nextOffset,
      };
    }
    case "empty":
    case "offline":
    case "unavailable":
      exactKeys(page, ["state"], context);
      return { state: page.state };
    case "rateLimited":
      exactKeys(page, ["state", "retryAtMs"], context);
      assertSafeCount(page.retryAtMs, `${context} retry time`);
      return { state: "rateLimited", retryAtMs: page.retryAtMs };
    default:
      throw new BridgeValidationError(`${context} state is invalid`);
  }
}

export function parseGifKeyTest(value: unknown): GifKeyTestOutcome {
  const context = "GIF key test";
  const result = record(value, context);
  exactKeys(result, ["outcome"], context);
  if (typeof result.outcome !== "string"
    || !(OUTCOMES as readonly string[]).includes(result.outcome)) {
    throw new BridgeValidationError(`${context} outcome is invalid`);
  }
  return result.outcome as GifKeyTestOutcome;
}

export function gifProviderKeyPresence(provider: string): Promise<boolean> {
  return invoke<unknown>("gif_provider_key_presence", { provider: providerId(provider) }).then((value) => {
    assertBoolean(value, "GIF key presence");
    return value;
  });
}

export function gifProviderKeySet(provider: string, key: string): Promise<void> {
  if (key.trim() === "" || key.length > 4_096) throw new BridgeValidationError("GIF key is invalid");
  return invoke<void>("gif_provider_key_set", { provider: providerId(provider), key });
}

export function gifProviderKeyClear(provider: string): Promise<void> {
  return invoke<void>("gif_provider_key_clear", { provider: providerId(provider) });
}

export function gifProviderPage(query: GifBridgeQuery): Promise<GifBridgePage> {
  if (query.mode !== "search" && query.mode !== "trending") {
    throw new BridgeValidationError("GIF page mode is invalid");
  }
  assertSafeCount(query.offset, "GIF page offset");
  return invoke<unknown>("gif_provider_page", {
    request: {
      provider: providerId(query.provider),
      mode: query.mode,
      query: query.query,
      offset: query.offset,
      rating: query.rating,
      locale: query.locale,
    },
  }).then(parseGifBridgePage);
}

export function gifProviderKeyTest(provider: string, key: string): Promise<GifKeyTestOutcome> {
  if (key.trim() === "" || key.length > 4_096) throw new BridgeValidationError("GIF key is invalid");
  return invoke<unknown>("gif_provider_key_test", {
    provider: providerId(provider),
    key,
  }).then(parseGifKeyTest);
}
