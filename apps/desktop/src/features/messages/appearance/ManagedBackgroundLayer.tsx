import { useEffect, useState, type CSSProperties } from "react";

import type { AppearanceBackground } from "../../../state/layout/appearanceSchema";
import { useI18n } from "../../../i18n/I18nProvider";
import { readManagedBackground } from "./managedBackgroundAssets";

type ManagedBackgroundState =
  | { status: "idle" | "loading" | "missing" | "corrupt" }
  | { status: "ready"; url: string };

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
  const state = useManagedBackgroundAsset(accountId, background);
  if (background.kind !== "managed-image" || state.status === "idle") {
    return null;
  }
  if (state.status === "loading") {
    return (
      <div
        className="messages-managed-background-fallback"
        aria-label={messages.messages.appearanceBackgroundLoading}
      />
    );
  }
  if (state.status === "missing" || state.status === "corrupt") {
    return (
      <div className="messages-managed-background-fallback" role="status">
        <span>{messages.messages.appearanceBackgroundUnavailable}</span>
        <button type="button" disabled={removeDisabled} onClick={onRemove}>
          {messages.messages.appearanceRemoveBackground}
        </button>
      </div>
    );
  }
  if (state.status !== "ready") return null;
  return (
    <div
      className="messages-managed-background"
      aria-hidden="true"
      style={
        {
          backgroundImage: `url("${state.url}")`,
          backgroundSize: background.fit,
          backgroundPosition: `${background.positionX * 100}% ${
            background.positionY * 100
          }%`,
          "--messages-background-blur": `${background.blur}px`,
          "--messages-background-dim": background.dim,
        } as CSSProperties
      }
      data-background-tint={background.tint}
    >
      <span />
    </div>
  );
}

function useManagedBackgroundAsset(
  accountId: string,
  background: AppearanceBackground,
): ManagedBackgroundState {
  const assetId =
    background.kind === "managed-image" ? background.assetId : null;
  const [state, setState] = useState<ManagedBackgroundState>({
    status: assetId === null ? "idle" : "loading",
  });

  useEffect(() => {
    let active = true;
    let objectUrl: string | null = null;
    if (assetId === null) {
      setState({ status: "idle" });
      return () => undefined;
    }
    setState({ status: "loading" });
    void readManagedBackground(accountId, assetId).then((result) => {
      if (!active) return;
      if (result.status !== "ready") {
        setState({ status: result.status });
        return;
      }
      objectUrl = URL.createObjectURL(result.asset.main);
      setState({ status: "ready", url: objectUrl });
    });
    return () => {
      active = false;
      if (objectUrl !== null) URL.revokeObjectURL(objectUrl);
    };
  }, [accountId, assetId]);

  return state;
}
