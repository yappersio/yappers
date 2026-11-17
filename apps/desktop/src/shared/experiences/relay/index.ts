// Relay pack manifest (design-system 2.6 and 4.6): the palettes and motion
// profile are eager; the art, decor and portal kits are lazy chunks.

import { definePack } from "../../theme/themePack";
import { RelayAppearanceSettings } from "./AppearanceSettings";
import { relayLabelsPreview, relayLabelsStore } from "./labels";
import { relayMeta } from "./meta";
import { RELAY_MOTION } from "./motionProfile";
import { RELAY_DARK_PALETTE } from "./palettes";
import { PreviewArt } from "./PreviewArt";
import { PhonePreviewArt } from "./PhonePreviewArt";

export const relayPack = definePack({
  ...relayMeta,
  palettes: { "relay-dark": RELAY_DARK_PALETTE },
  motion: RELAY_MOTION,
  art: async () => {
    const [avatar, empty] = await Promise.all([
      import("./art/renderAvatar"),
      import("./art/renderEmpty"),
    ]);
    return {
      renderAvatar: avatar.renderAvatar,
      renderEmpty: empty.renderEmpty,
    };
  },
  decor: () => import("./decor").then((module) => module.relayDecor),
  portals: async () => {
    // The space portal first: the quick portal and the handoff build their
    // directors from it when they load (vitest's module runner hands a module
    // that is still loading to a parallel importer).
    const space = await import("./portal/spacePortal");
    const [quick, handoff, peer, accent] = await Promise.all([
      import("./portal/quickPortal"),
      import("./portal/handoff"),
      import("./portal/peerAccent"),
      import("./portal/switchAccent"),
    ]);
    return {
      spacePortal: space.spacePortal,
      quickPortal: quick.quickPortal,
      handoff: handoff.handoff,
      peerAccent: peer.peerAccent,
      switchAccent: accent.switchAccent,
    };
  },
  previewArt: PreviewArt,
  phonePreviewArt: PhonePreviewArt,
  mobile: () => import("./mobile").then((module) => module.relayMobileKit),
  // The concept's #voice keeps the session's context column (link map, peers).
  voiceContext: "session",
  memberPanel: {
    kind: "peers", grouping: "presence", collapsible: false, action: "none", foot: "none",
    metrics: { row: 46, head: 32, gap: 0, avatar: 38 }, count: "padded-caps",
    kicker: true, waitingNote: true, paddedCounts: true,
  },
  activityTrafficSlots: 8,
  bubbleRadiusMax: 12,
  attachmentRowTools: true,
  navLabels: relayLabelsStore,
  appearancePreview: relayLabelsPreview,
  appearanceSettings: RelayAppearanceSettings,
  appearanceSettingsPlacement: "rendering",
});
