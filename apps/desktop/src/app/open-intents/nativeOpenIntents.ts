import { isTauri } from "@tauri-apps/api/core";
import {
  getCurrent,
  onOpenUrl,
} from "@tauri-apps/plugin-deep-link";
import { useEffect } from "react";

import { openIntentCoordinator } from "./OpenIntentCoordinator";
import { parseOpenIntent } from "./parseOpenIntent";
import type {
  AppOpenIntent,
  OpenIntentRejection,
} from "./types";

const MAX_URLS_PER_ACTIVATION = 8;

export interface NativeDeepLinkSource {
  getCurrent(): Promise<string[] | null>;
  onOpenUrl(handler: (urls: string[]) => void): Promise<() => void>;
}

export interface NativeOpenIntentSink {
  accept(intent: AppOpenIntent): void;
  reject(reason: OpenIntentRejection): void;
}

const productionSource: NativeDeepLinkSource = {
  getCurrent,
  onOpenUrl,
};

const productionSink: NativeOpenIntentSink = {
  accept: (intent) => {
    openIntentCoordinator.accept(intent);
  },
  reject: (reason) => {
    openIntentCoordinator.reject(reason);
  },
};

export async function startNativeOpenIntentIntake(
  source: NativeDeepLinkSource,
  sink: NativeOpenIntentSink,
): Promise<() => void> {
  let active = true;
  const consume = (urls: unknown) => {
    if (active) consumeNativeUrls(urls, sink);
  };
  const unlisten = await source.onOpenUrl(consume);
  try {
    consume(await source.getCurrent());
  } catch (error) {
    unlisten();
    throw error;
  }
  return () => {
    active = false;
    unlisten();
  };
}

export function consumeNativeUrls(
  input: unknown,
  sink: NativeOpenIntentSink,
): void {
  if (input === null) return;
  if (!Array.isArray(input)) {
    sink.reject("invalid-url");
    return;
  }
  if (input.length > MAX_URLS_PER_ACTIVATION) {
    sink.reject("queue-overflow");
  }
  for (const candidate of input.slice(0, MAX_URLS_PER_ACTIVATION)) {
    if (typeof candidate !== "string") {
      sink.reject("invalid-url");
      continue;
    }
    const parsed = parseOpenIntent(candidate);
    if (parsed.ok) {
      sink.accept(parsed.intent);
    } else {
      sink.reject(parsed.error);
    }
  }
}

export function NativeOpenIntentOwner() {
  useEffect(() => {
    if (!isTauri()) return;
    let cleanup: (() => void) | null = null;
    let cancelled = false;
    void startNativeOpenIntentIntake(productionSource, productionSink)
      .then((unlisten) => {
        if (cancelled) {
          unlisten();
        } else {
          cleanup = unlisten;
        }
      })
      .catch(() => {
        if (!cancelled) productionSink.reject("open-intent-unavailable");
      });
    return () => {
      cancelled = true;
      cleanup?.();
    };
  }, []);
  return null;
}
