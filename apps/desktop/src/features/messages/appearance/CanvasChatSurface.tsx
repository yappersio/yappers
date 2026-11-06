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
 * A chat in a Workspace window (the Canvas): the one place a chat takes the
 * reader's appearance (design-system 10.9). Its background lies behind the
 * chat, its bubbles and their corner are attributes and variables the chat's
 * rows read, and it registers for the inspector's live preview. Every other
 * chat view draws the look's own style.
 */
export function CanvasChatSurface({
  accountId,
  children,
}: {
  accountId: string;
  children: ReactNode;
}) {
  const document = useUiLayoutStore((state) => state.document);
  const commitAppearance = useUiLayoutStore((state) => state.commitAppearance);
  const layer =
    document !== null && document.accountId === accountId
      ? document.messages.canvas.appearance
      : null;
  const appearance = layer === null ? PLAIN : resolveAppearance(layer);
  const surface = useAppearanceSurface({ scope: "canvas", accountId }, appearance);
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
            void commitAppearance(
              { scope: "canvas", accountId },
              { ...layer, background: { kind: "none" } },
            );
          }}
        />
      </AppearanceSurfaceProvider>
      {children}
    </div>
  );
}
