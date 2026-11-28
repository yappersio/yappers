import type { ReactNode } from "react";

import { anatomyProps } from "../../../shared/ui/anatomy";
import { createDefaultAppearance } from "../../../state/layout/appearanceSchema";
import { useUiLayoutStore } from "../../../state/layout/uiLayoutStore";
import {
  AppearanceSurfaceProvider,
  appearanceAttributes,
  useAppearanceSurface,
} from "./appearancePresentation";
import { resolveAppearance } from "./appearanceResolver";
import { ManagedBackgroundLayer } from "./ManagedBackgroundLayer";

const PLAIN = createDefaultAppearance();

/**
 * A conversation in a Workspace window (the Canvas): its own appearance layer
 * (design-system 10.9), keyed by the conversation so side-by-side chats never
 * share a background. Its background lies behind the chat, its bubbles and
 * their corner are attributes and variables the chat's rows read, and it
 * registers for the inspector's live preview. Every other chat view draws the
 * look's own style.
 */
export function CanvasChatSurface({
  accountId,
  chatId,
  children,
}: {
  accountId: string;
  /** The conversation's stable key in the Workspace (`sourceKey`). */
  chatId: string;
  children: ReactNode;
}) {
  const document = useUiLayoutStore((state) => state.document);
  const commitAppearance = useUiLayoutStore((state) => state.commitAppearance);
  const target = { scope: "chat" as const, accountId, chatId };
  const layer =
    document !== null && document.accountId === accountId
      ? document.messages.canvas.chats[chatId] ?? document.messages.defaults.appearance
      : null;
  const appearance = layer === null ? PLAIN : resolveAppearance(layer);
  const surface = useAppearanceSurface(target, appearance);
  return (
    <div
      ref={surface.ref}
      {...anatomyProps("div", {
        "data-scope": "canvas-chat",
        "data-part": "root",
        ...appearanceAttributes(appearance),
      })}
    >
      <AppearanceSurfaceProvider value={surface.context}>
        <ManagedBackgroundLayer
          accountId={accountId}
          background={appearance.background}
          onRemove={() => {
            if (layer === null) return;
            void commitAppearance(target, { ...layer, background: { kind: "none" } });
          }}
        />
      </AppearanceSurfaceProvider>
      {children}
    </div>
  );
}
