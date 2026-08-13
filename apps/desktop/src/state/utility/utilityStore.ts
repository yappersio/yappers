import { useStore } from "zustand";
import { createStore, type StoreApi } from "zustand/vanilla";
import type {
  AppearanceConfig,
  AppearanceOverrides,
  MessagesAppearanceTarget,
} from "../layout/appearanceSchema";
import { sameMessagesAppearanceTarget } from "../layout/appearanceSchema";

export const focusOrigins = [
  "activity-trigger",
  "profile-trigger",
  "add-person-trigger",
  "friend-code-qr-trigger",
  "device-trigger",
  "device-pair-trigger",
  "device-admin-trigger",
  "device-revoke-trigger",
  "conversation-profile-trigger",
  "conversation-clear-trigger",
  "canvas-create-trigger",
  "canvas-actions-trigger",
  "canvas-delete-trigger",
  "people-row-actions-trigger",
  "dock-folder-actions-trigger",
  "space-channel-create-trigger",
  "space-channel-actions-trigger",
  "space-category-create-trigger",
  "space-category-actions-trigger",
  "space-share-link-trigger",
  "space-join-link-trigger",
  "space-settings-trigger",
  "space-join-requests",
  "space-member-actions-trigger",
  "messages-appearance-trigger",
  "command-shortcut",
  "inspector-help-trigger",
  "route-fallback",
] as const;

export type FocusOrigin = (typeof focusOrigins)[number];

export type InspectorDescriptor =
  | {
      kind: "network-activity";
      target: { scope: "recent" };
      origin: "activity-trigger";
    }
  | {
      kind: "device-detail";
      target: { deviceId: string; deviceGeneration: number };
      origin: "device-trigger" | "command-shortcut";
    }
  | {
      kind: "conversation-profile";
      target: { accountId: string; peerAccountId: string };
      origin:
        "conversation-profile-trigger" | "command-shortcut" | "route-fallback";
    }
  | {
      kind: "messages-appearance";
      target: MessagesAppearanceTarget;
      origin: "messages-appearance-trigger";
    }
  | {
      kind: "space-settings";
      target: SpaceInspectorTarget;
      origin: "space-settings-trigger";
    }
  | {
      kind: "space-join-requests";
      target: SpaceInspectorTarget;
      origin: "space-join-requests";
    };

export interface SpaceInspectorTarget {
  accountId: string;
  spaceId: string;
}

type InspectorDescriptorKind = InspectorDescriptor["kind"];
type InspectorDescriptorForKind<Kind extends InspectorDescriptorKind> = Extract<
  InspectorDescriptor,
  { kind: Kind }
>;
type InspectorDescriptorDefinition<Kind extends InspectorDescriptorKind> = {
  origins: readonly InspectorDescriptorForKind<Kind>["origin"][];
  targetIsValid(
    target: unknown,
  ): target is InspectorDescriptorForKind<Kind>["target"];
};
type InspectorDescriptorRegistry = {
  [Kind in InspectorDescriptorKind]: InspectorDescriptorDefinition<Kind>;
};

export const inspectorDescriptorRegistry: InspectorDescriptorRegistry = {
  "network-activity": {
    origins: ["activity-trigger"],
    targetIsValid: isRecentActivityTarget,
  },
  "device-detail": {
    origins: ["device-trigger", "command-shortcut"],
    targetIsValid: isDeviceTarget,
  },
  "conversation-profile": {
    origins: [
      "conversation-profile-trigger",
      "command-shortcut",
      "route-fallback",
    ],
    targetIsValid: isConversationTarget,
  },
  "messages-appearance": {
    origins: ["messages-appearance-trigger"],
    targetIsValid: isMessagesAppearanceTarget,
  },
  "space-settings": {
    origins: ["space-settings-trigger"],
    targetIsValid: isSpaceInspectorTarget,
  },
  "space-join-requests": {
    origins: ["space-join-requests"],
    targetIsValid: isSpaceInspectorTarget,
  },
};

export type ModalDescriptor =
  | {
      kind: "profile-edit";
      target: { accountId: string };
      origin: FocusOrigin;
    }
  | {
      kind: "friend-request";
      target: { accountId: string };
      origin: FocusOrigin;
    }
  | {
      kind: "friend-code-qr";
      target: { accountId: string };
      origin: FocusOrigin;
    }
  | {
      kind: "pair-device";
      target: { accountId: string };
      origin: FocusOrigin;
    }
  | {
      kind: "enable-device-admin";
      target: { accountId: string };
      origin: FocusOrigin;
    }
  | {
      kind: "revoke-device";
      target: { deviceId: string; deviceGeneration: number };
      origin: FocusOrigin;
    }
  | {
      kind: "clear-conversation";
      target: { accountId: string; peerAccountId: string };
      origin: FocusOrigin;
    }
  | {
      kind: "block-contact";
      target: { accountId: string; peerAccountId: string };
      origin: "people-row-actions-trigger";
    }
  | {
      kind: "canvas-create";
      target: { accountId: string };
      origin: "canvas-create-trigger";
    }
  | {
      kind: "canvas-rename";
      target: { accountId: string; canvasId: string };
      origin: "canvas-actions-trigger";
    }
  | {
      kind: "dock-folder-rename";
      target: { accountId: string; folderId: string };
      origin: "dock-folder-actions-trigger";
    }
  | {
      kind: "delete-canvas";
      target: { accountId: string; canvasId: string };
      origin: FocusOrigin;
    }
  | {
      kind: "space-channel-create";
      target: SpaceModalTarget;
      origin: "space-channel-create-trigger";
    }
  | {
      kind: "space-channel-edit";
      target: SpaceModalTarget & { channelId: string };
      origin: "space-channel-actions-trigger";
    }
  | {
      kind: "space-channel-archive";
      target: SpaceModalTarget & { channelId: string };
      origin: "space-channel-actions-trigger";
    }
  | SpaceChannelAssignCategoryModalDescriptor
  | {
      kind: "space-category-create";
      target: SpaceModalTarget;
      origin: "space-category-create-trigger";
    }
  | {
      kind: "space-category-edit";
      target: SpaceModalTarget & { categoryId: string };
      origin: "space-category-actions-trigger";
    }
  | {
      kind: "space-category-archive";
      target: SpaceModalTarget & { categoryId: string };
      origin: "space-category-actions-trigger";
    }
  | {
      kind: "space-share-link";
      target: SpaceModalTarget;
      origin: "space-share-link-trigger";
    }
  | {
      kind: "space-join-link";
      target: { accountId: string };
      origin: "space-join-link-trigger";
    }
  | SpaceMemberGovernanceModalDescriptor;

export interface SpaceModalTarget {
  accountId: string;
  spaceId: string;
  baseRoomRevision: string;
}

export interface SpaceChannelAssignCategoryModalDescriptor {
  kind: "space-channel-assign-category";
  target: SpaceModalTarget & { channelId: string };
  origin: "space-channel-actions-trigger";
}

export type SpaceMemberGovernanceModalKind =
  | "space-member-transfer-ownership"
  | "space-member-remove"
  | "space-member-ban";

export type SpaceMemberGovernanceModalDescriptor = {
  [Kind in SpaceMemberGovernanceModalKind]: {
    kind: Kind;
    target: SpaceModalTarget & { targetAccountId: string };
    origin: "space-member-actions-trigger";
  };
}[SpaceMemberGovernanceModalKind];

type ModalDescriptorKind = ModalDescriptor["kind"];
type ModalDescriptorForKind<Kind extends ModalDescriptorKind> = Extract<
  ModalDescriptor,
  { kind: Kind }
>;
type ModalDescriptorDefinition<Kind extends ModalDescriptorKind> = {
  origins: readonly ModalDescriptorForKind<Kind>["origin"][];
  targetIsValid(
    target: unknown,
  ): target is ModalDescriptorForKind<Kind>["target"];
  focusTarget(target: ModalDescriptorForKind<Kind>["target"]): string | null;
};
type ModalDescriptorRegistry = {
  [Kind in ModalDescriptorKind]: ModalDescriptorDefinition<Kind>;
};

export const modalDescriptorRegistry: ModalDescriptorRegistry = {
  "profile-edit": {
    origins: ["profile-trigger"],
    targetIsValid: isAccountTarget,
    focusTarget: () => null,
  },
  "friend-request": {
    origins: ["add-person-trigger", "command-shortcut", "route-fallback"],
    targetIsValid: isAccountTarget,
    focusTarget: () => null,
  },
  "friend-code-qr": {
    origins: ["friend-code-qr-trigger"],
    targetIsValid: isAccountTarget,
    focusTarget: () => null,
  },
  "pair-device": {
    origins: ["device-pair-trigger"],
    targetIsValid: isAccountTarget,
    focusTarget: () => null,
  },
  "enable-device-admin": {
    origins: ["device-admin-trigger"],
    targetIsValid: isAccountTarget,
    focusTarget: () => null,
  },
  "revoke-device": {
    origins: ["device-revoke-trigger"],
    targetIsValid: isDeviceTarget,
    focusTarget: (target) =>
      `device:${target.deviceId}:${target.deviceGeneration}`,
  },
  "clear-conversation": {
    origins: ["conversation-clear-trigger"],
    targetIsValid: isConversationTarget,
    focusTarget: (target) => `conversation:${target.peerAccountId}`,
  },
  "block-contact": {
    origins: ["people-row-actions-trigger"],
    targetIsValid: isConversationTarget,
    focusTarget: (target) => `person:${target.peerAccountId}`,
  },
  "canvas-create": {
    origins: ["canvas-create-trigger"],
    targetIsValid: isAccountTarget,
    focusTarget: () => null,
  },
  "canvas-rename": {
    origins: ["canvas-actions-trigger"],
    targetIsValid: isCanvasTarget,
    focusTarget: (target) => `canvas:${target.canvasId}`,
  },
  "dock-folder-rename": {
    origins: ["dock-folder-actions-trigger"],
    targetIsValid: isDockFolderTarget,
    focusTarget: (target) => `dock-folder:${target.folderId}`,
  },
  "delete-canvas": {
    origins: ["canvas-delete-trigger"],
    targetIsValid: isCanvasTarget,
    focusTarget: (target) => `canvas:${target.canvasId}`,
  },
  "space-channel-create": {
    origins: ["space-channel-create-trigger"],
    targetIsValid: isSpaceModalTarget,
    focusTarget: (target) => `space-channel-create:${target.spaceId}`,
  },
  "space-channel-edit": {
    origins: ["space-channel-actions-trigger"],
    targetIsValid: isSpaceChannelTarget,
    focusTarget: (target) => `space-channel:${target.channelId}`,
  },
  "space-channel-archive": {
    origins: ["space-channel-actions-trigger"],
    targetIsValid: isSpaceChannelTarget,
    focusTarget: (target) => `space-channel-create:${target.spaceId}`,
  },
  "space-channel-assign-category": {
    origins: ["space-channel-actions-trigger"],
    targetIsValid: isSpaceChannelTarget,
    focusTarget: (target) => `space-channel:${target.channelId}`,
  },
  "space-category-create": {
    origins: ["space-category-create-trigger"],
    targetIsValid: isSpaceModalTarget,
    focusTarget: (target) => `space-category-create:${target.spaceId}`,
  },
  "space-category-edit": {
    origins: ["space-category-actions-trigger"],
    targetIsValid: isSpaceCategoryTarget,
    focusTarget: (target) => `space-category:${target.categoryId}`,
  },
  "space-category-archive": {
    origins: ["space-category-actions-trigger"],
    targetIsValid: isSpaceCategoryTarget,
    focusTarget: (target) => `space-category-create:${target.spaceId}`,
  },
  "space-share-link": {
    origins: ["space-share-link-trigger"],
    targetIsValid: isSpaceModalTarget,
    focusTarget: (target) => `space-share-link:${target.spaceId}`,
  },
  "space-join-link": {
    origins: ["space-join-link-trigger"],
    targetIsValid: isAccountTarget,
    focusTarget: (target) => `space-join-link:${target.accountId}`,
  },
  "space-member-transfer-ownership": {
    origins: ["space-member-actions-trigger"],
    targetIsValid: isSpaceMemberTarget,
    focusTarget: (target) => `space-member:${target.targetAccountId}`,
  },
  "space-member-remove": {
    origins: ["space-member-actions-trigger"],
    targetIsValid: isSpaceMemberTarget,
    focusTarget: (target) => `space-member:${target.targetAccountId}`,
  },
  "space-member-ban": {
    origins: ["space-member-actions-trigger"],
    targetIsValid: isSpaceMemberTarget,
    focusTarget: (target) => `space-member:${target.targetAccountId}`,
  },
};

export interface CommandDescriptor {
  kind: "command";
  target: { scope: "global" };
  origin: FocusOrigin;
}

export interface FloatingDescriptor {
  kind: "inspector-help";
  target: { inspectorKind: InspectorDescriptor["kind"] };
  ownerSessionId: number;
  origin: FocusOrigin;
}

type ClosedSlot = { status: "closed" };
type OpenSlot<Descriptor> = {
  status: "open";
  descriptor: Descriptor;
  sessionId: number;
};

export type InspectorSlot = ClosedSlot | OpenSlot<InspectorDescriptor>;
export type ModalSlot =
  | ClosedSlot
  | (OpenSlot<ModalDescriptor> & {
      dismissBlocked: boolean;
    });
export type CommandSlot =
  | ClosedSlot
  | (OpenSlot<CommandDescriptor> & {
      query: string;
      selectedResultId: string | null;
      requestGeneration: number;
    });
export type FloatingSlot = ClosedSlot | OpenSlot<FloatingDescriptor>;

export type DismissedUtility = "floating" | "modal" | "command" | "inspector";

export type ModalCloseReason =
  "user" | "completed" | "invalid-target-or-system";

export type ModalCloseResult =
  | { status: "closed"; reason: ModalCloseReason }
  | { status: "blocked"; reason: "dismiss-blocked" }
  | { status: "stale-or-absent" };

export type ModalDismissBlockResult =
  | { status: "updated"; dismissBlocked: boolean }
  | { status: "stale-or-absent" };

export type DismissTopResult =
  | { status: "dismissed"; utility: DismissedUtility }
  | { status: "blocked"; utility: "modal" }
  | { status: "none" };

export interface AppearancePreviewSession {
  ownerSessionId: number;
  generation: number;
  target: MessagesAppearanceTarget;
  appearance: AppearanceConfig | AppearanceOverrides;
}

export interface UtilityState {
  inspector: InspectorSlot;
  modal: ModalSlot;
  command: CommandSlot;
  floating: FloatingSlot;
  focusReturn: FocusOrigin | null;
  focusReturnTarget: string | null;
  appearancePreview: AppearancePreviewSession | null;
  openInspector(descriptor: InspectorDescriptor): boolean;
  toggleInspector(descriptor: InspectorDescriptor): boolean;
  closeInspector(sessionId?: number): boolean;
  previewAppearance(preview: AppearancePreviewSession): boolean;
  clearAppearancePreview(sessionId: number): boolean;
  openModal(descriptor: ModalDescriptor): boolean;
  setModalDismissBlocked(
    sessionId: number,
    dismissBlocked: boolean,
  ): ModalDismissBlockResult;
  closeModal(sessionId: number, reason: ModalCloseReason): ModalCloseResult;
  openCommand(descriptor: CommandDescriptor): boolean;
  updateCommandQuery(sessionId: number, query: string): boolean;
  selectCommandResult(sessionId: number, resultId: string | null): boolean;
  closeCommand(sessionId?: number): boolean;
  openFloating(descriptor: FloatingDescriptor): boolean;
  closeFloating(sessionId?: number): boolean;
  dismissTop(): DismissTopResult;
  clearFocusReturn(): void;
  reset(): void;
}

export type UtilityStore = StoreApi<UtilityState>;

const closed = (): ClosedSlot => ({ status: "closed" });

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function hasExactKeys(
  value: Record<string, unknown>,
  keys: readonly string[],
): boolean {
  const actual = Object.keys(value).sort();
  const expected = [...keys].sort();
  return (
    actual.length === expected.length &&
    actual.every((key, index) => key === expected[index])
  );
}

function hasNonEmptyString(
  value: Record<string, unknown>,
  key: string,
): boolean {
  return typeof value[key] === "string" && value[key].length > 0;
}

function isAccountTarget(value: unknown): value is { accountId: string } {
  return (
    isRecord(value) &&
    hasExactKeys(value, ["accountId"]) &&
    hasNonEmptyString(value, "accountId")
  );
}

function isDeviceTarget(
  value: unknown,
): value is { deviceId: string; deviceGeneration: number } {
  return (
    isRecord(value) &&
    hasExactKeys(value, ["deviceId", "deviceGeneration"]) &&
    hasNonEmptyString(value, "deviceId") &&
    typeof value.deviceGeneration === "number" &&
    Number.isSafeInteger(value.deviceGeneration) &&
    value.deviceGeneration >= 0
  );
}

function isConversationTarget(
  value: unknown,
): value is { accountId: string; peerAccountId: string } {
  return (
    isRecord(value) &&
    hasExactKeys(value, ["accountId", "peerAccountId"]) &&
    hasNonEmptyString(value, "accountId") &&
    hasNonEmptyString(value, "peerAccountId")
  );
}

function isCanvasTarget(
  value: unknown,
): value is { accountId: string; canvasId: string } {
  return (
    isRecord(value) &&
    hasExactKeys(value, ["accountId", "canvasId"]) &&
    hasNonEmptyString(value, "accountId") &&
    hasNonEmptyString(value, "canvasId")
  );
}

function isDockFolderTarget(
  value: unknown,
): value is { accountId: string; folderId: string } {
  return (
    isRecord(value) &&
    hasExactKeys(value, ["accountId", "folderId"]) &&
    hasNonEmptyString(value, "accountId") &&
    hasNonEmptyString(value, "folderId")
  );
}

function isSpaceInspectorTarget(value: unknown): value is SpaceInspectorTarget {
  return (
    isRecord(value) &&
    hasExactKeys(value, ["accountId", "spaceId"]) &&
    hasNonEmptyString(value, "accountId") &&
    hasNonEmptyString(value, "spaceId")
  );
}

function isRecentActivityTarget(
  value: unknown,
): value is Extract<
  InspectorDescriptor,
  { kind: "network-activity" }
>["target"] {
  return (
    isRecord(value) &&
    hasExactKeys(value, ["scope"]) &&
    value.scope === "recent"
  );
}

function isMessagesAppearanceTarget(
  value: unknown,
): value is MessagesAppearanceTarget {
  if (!isRecord(value) || !hasNonEmptyString(value, "accountId")) return false;
  switch (value.scope) {
    case "defaults":
    case "classic":
      return hasExactKeys(value, ["accountId", "scope"]);
    case "canvas":
      return (
        hasExactKeys(value, ["accountId", "canvasId", "scope"]) &&
        hasNonEmptyString(value, "canvasId")
      );
    case "panel":
      return (
        hasExactKeys(value, ["accountId", "canvasId", "panelId", "scope"]) &&
        hasNonEmptyString(value, "canvasId") &&
        hasNonEmptyString(value, "panelId")
      );
    default:
      return false;
  }
}

export function isValidInspectorDescriptor(
  descriptor: unknown,
): descriptor is InspectorDescriptor {
  if (
    !isRecord(descriptor) ||
    !hasExactKeys(descriptor, ["kind", "origin", "target"]) ||
    !isInspectorDescriptorKind(descriptor.kind) ||
    !isFocusOrigin(descriptor.origin)
  ) {
    return false;
  }
  return inspectorDescriptorMatchesKind({
    kind: descriptor.kind,
    origin: descriptor.origin,
    target: descriptor.target,
  });
}

function isSpaceModalTarget(value: unknown): value is SpaceModalTarget {
  return (
    isRecord(value) &&
    hasExactKeys(value, ["accountId", "baseRoomRevision", "spaceId"]) &&
    hasNonEmptyString(value, "accountId") &&
    hasNonEmptyString(value, "spaceId") &&
    hasNonEmptyString(value, "baseRoomRevision")
  );
}

function isSpaceChannelTarget(
  value: unknown,
): value is SpaceModalTarget & { channelId: string } {
  return (
    isRecord(value) &&
    hasExactKeys(value, [
      "accountId",
      "baseRoomRevision",
      "channelId",
      "spaceId",
    ]) &&
    hasNonEmptyString(value, "accountId") &&
    hasNonEmptyString(value, "spaceId") &&
    hasNonEmptyString(value, "baseRoomRevision") &&
    hasNonEmptyString(value, "channelId")
  );
}

function isSpaceCategoryTarget(
  value: unknown,
): value is SpaceModalTarget & { categoryId: string } {
  return (
    isRecord(value) &&
    hasExactKeys(value, [
      "accountId",
      "baseRoomRevision",
      "categoryId",
      "spaceId",
    ]) &&
    hasNonEmptyString(value, "accountId") &&
    hasNonEmptyString(value, "spaceId") &&
    hasNonEmptyString(value, "baseRoomRevision") &&
    hasNonEmptyString(value, "categoryId")
  );
}

function isSpaceMemberTarget(
  value: unknown,
): value is SpaceModalTarget & { targetAccountId: string } {
  return (
    isRecord(value) &&
    hasExactKeys(value, [
      "accountId",
      "baseRoomRevision",
      "spaceId",
      "targetAccountId",
    ]) &&
    hasNonEmptyString(value, "accountId") &&
    hasNonEmptyString(value, "spaceId") &&
    hasNonEmptyString(value, "baseRoomRevision") &&
    hasNonEmptyString(value, "targetAccountId")
  );
}

function isModalDescriptorKind(value: unknown): value is ModalDescriptorKind {
  return (
    typeof value === "string" && Object.hasOwn(modalDescriptorRegistry, value)
  );
}

function isFocusOrigin(value: unknown): value is FocusOrigin {
  return (
    typeof value === "string" && focusOrigins.includes(value as FocusOrigin)
  );
}

function isInspectorDescriptorKind(
  value: unknown,
): value is InspectorDescriptorKind {
  return (
    typeof value === "string" &&
    Object.hasOwn(inspectorDescriptorRegistry, value)
  );
}

function inspectorDescriptorMatchesKind<
  Kind extends InspectorDescriptorKind,
>(descriptor: {
  kind: Kind;
  origin: unknown;
  target: unknown;
}): descriptor is InspectorDescriptorForKind<Kind> {
  const definition = inspectorDescriptorRegistry[descriptor.kind];
  return (
    definition.origins.some((origin) => origin === descriptor.origin) &&
    definition.targetIsValid(descriptor.target)
  );
}

function modalDescriptorMatchesKind<
  Kind extends ModalDescriptorKind,
>(descriptor: {
  kind: Kind;
  origin: unknown;
  target: unknown;
}): descriptor is ModalDescriptorForKind<Kind> {
  const definition = modalDescriptorRegistry[descriptor.kind];
  return (
    definition.origins.some((origin) => origin === descriptor.origin) &&
    definition.targetIsValid(descriptor.target)
  );
}

export function isValidModalDescriptor(
  descriptor: unknown,
): descriptor is ModalDescriptor {
  if (
    !isRecord(descriptor) ||
    !hasExactKeys(descriptor, ["kind", "origin", "target"]) ||
    !isModalDescriptorKind(descriptor.kind) ||
    !isFocusOrigin(descriptor.origin)
  ) {
    return false;
  }
  return modalDescriptorMatchesKind({
    kind: descriptor.kind,
    origin: descriptor.origin,
    target: descriptor.target,
  });
}

function sameInspector(
  current: InspectorDescriptor,
  next: InspectorDescriptor,
): boolean {
  if (current.kind !== next.kind) return false;
  switch (current.kind) {
    case "network-activity":
      return (
        next.kind === current.kind && current.target.scope === next.target.scope
      );
    case "device-detail":
      return (
        next.kind === current.kind &&
        current.target.deviceId === next.target.deviceId &&
        current.target.deviceGeneration === next.target.deviceGeneration
      );
    case "conversation-profile":
      return (
        next.kind === current.kind &&
        current.target.accountId === next.target.accountId &&
        current.target.peerAccountId === next.target.peerAccountId
      );
    case "messages-appearance":
      return (
        next.kind === current.kind &&
        sameMessagesAppearanceTarget(current.target, next.target)
      );
    case "space-settings":
    case "space-join-requests":
      return (
        next.kind === current.kind &&
        current.target.accountId === next.target.accountId &&
        current.target.spaceId === next.target.spaceId
      );
  }
}

export function createUtilityStore(): UtilityStore {
  let nextSessionId = 1;
  const sessionId = () => nextSessionId++;
  return createStore<UtilityState>()((set, get) => ({
    inspector: closed(),
    modal: closed(),
    command: closed(),
    floating: closed(),
    focusReturn: null,
    focusReturnTarget: null,
    appearancePreview: null,
    openInspector: (descriptor) => {
      const state = get();
      if (
        state.modal.status === "open" ||
        !isValidInspectorDescriptor(descriptor)
      ) {
        return false;
      }
      if (
        state.inspector.status === "open" &&
        sameInspector(state.inspector.descriptor, descriptor)
      ) {
        return true;
      }
      set({
        inspector: { status: "open", descriptor, sessionId: sessionId() },
        command: closed(),
        floating: closed(),
        focusReturn: null,
        focusReturnTarget: null,
        appearancePreview: null,
      });
      return true;
    },
    toggleInspector: (descriptor) => {
      if (!isValidInspectorDescriptor(descriptor)) return false;
      const state = get();
      if (
        state.inspector.status === "open" &&
        sameInspector(state.inspector.descriptor, descriptor)
      ) {
        return state.closeInspector(state.inspector.sessionId);
      }
      return state.openInspector(descriptor);
    },
    closeInspector: (expectedSessionId) => {
      const state = get();
      if (
        state.inspector.status === "closed" ||
        (expectedSessionId !== undefined &&
          state.inspector.sessionId !== expectedSessionId)
      ) {
        return false;
      }
      set({
        inspector: closed(),
        floating: closed(),
        focusReturn: state.inspector.descriptor.origin,
        focusReturnTarget: inspectorFocusTarget(state.inspector.descriptor),
        appearancePreview: null,
      });
      return true;
    },
    previewAppearance: (preview) => {
      const state = get();
      if (
        state.inspector.status !== "open" ||
        state.inspector.sessionId !== preview.ownerSessionId ||
        state.inspector.descriptor.kind !== "messages-appearance" ||
        !sameMessagesAppearanceTarget(
          state.inspector.descriptor.target,
          preview.target,
        ) ||
        (state.appearancePreview !== null &&
          state.appearancePreview.ownerSessionId === preview.ownerSessionId &&
          preview.generation < state.appearancePreview.generation)
      ) {
        return false;
      }
      set({ appearancePreview: preview });
      return true;
    },
    clearAppearancePreview: (expectedSessionId) => {
      const state = get();
      if (
        state.appearancePreview === null ||
        state.appearancePreview.ownerSessionId !== expectedSessionId
      ) {
        return false;
      }
      set({ appearancePreview: null });
      return true;
    },
    openModal: (descriptor) => {
      if (
        get().modal.status === "open" ||
        !isValidModalDescriptor(descriptor)
      ) {
        return false;
      }
      set({
        modal: {
          status: "open",
          descriptor,
          sessionId: sessionId(),
          dismissBlocked: false,
        },
        inspector: closed(),
        command: closed(),
        floating: closed(),
        focusReturn: null,
        focusReturnTarget: null,
        appearancePreview: null,
      });
      return true;
    },
    setModalDismissBlocked: (expectedSessionId, dismissBlocked) => {
      const state = get();
      if (
        state.modal.status === "closed" ||
        state.modal.sessionId !== expectedSessionId
      ) {
        return { status: "stale-or-absent" };
      }
      set({
        modal: {
          ...state.modal,
          dismissBlocked,
        },
      });
      return { status: "updated", dismissBlocked };
    },
    closeModal: (expectedSessionId, reason) => {
      const state = get();
      if (
        state.modal.status === "closed" ||
        state.modal.sessionId !== expectedSessionId
      ) {
        return { status: "stale-or-absent" };
      }
      if (state.modal.dismissBlocked && reason === "user") {
        return { status: "blocked", reason: "dismiss-blocked" };
      }
      set({
        modal: closed(),
        focusReturn: state.modal.descriptor.origin,
        focusReturnTarget: modalFocusTarget(state.modal.descriptor),
      });
      return { status: "closed", reason };
    },
    openCommand: (descriptor) => {
      if (get().modal.status === "open") return false;
      set({
        command: {
          status: "open",
          descriptor,
          sessionId: sessionId(),
          query: "",
          selectedResultId: null,
          requestGeneration: 0,
        },
        inspector: closed(),
        floating: closed(),
        focusReturn: null,
        focusReturnTarget: null,
        appearancePreview: null,
      });
      return true;
    },
    updateCommandQuery: (expectedSessionId, query) => {
      const state = get();
      if (
        state.command.status === "closed" ||
        state.command.sessionId !== expectedSessionId
      ) {
        return false;
      }
      set({
        command: {
          ...state.command,
          query: query.slice(0, 160),
          selectedResultId: null,
          requestGeneration: state.command.requestGeneration + 1,
        },
      });
      return true;
    },
    selectCommandResult: (expectedSessionId, resultId) => {
      const state = get();
      if (
        state.command.status === "closed" ||
        state.command.sessionId !== expectedSessionId
      ) {
        return false;
      }
      set({
        command: {
          ...state.command,
          selectedResultId: resultId,
        },
      });
      return true;
    },
    closeCommand: (expectedSessionId) => {
      const state = get();
      if (
        state.command.status === "closed" ||
        (expectedSessionId !== undefined &&
          state.command.sessionId !== expectedSessionId)
      ) {
        return false;
      }
      set({
        command: closed(),
        floating: closed(),
        focusReturn: null,
        focusReturnTarget: null,
        appearancePreview: null,
      });
      return true;
    },
    openFloating: (descriptor) => {
      const state = get();
      const ownerMatches =
        (state.inspector.status === "open" &&
          state.inspector.sessionId === descriptor.ownerSessionId) ||
        (state.command.status === "open" &&
          state.command.sessionId === descriptor.ownerSessionId);
      if (!ownerMatches || state.modal.status === "open") return false;
      set({
        floating: {
          status: "open",
          descriptor,
          sessionId: sessionId(),
        },
        focusReturn: null,
        focusReturnTarget: null,
      });
      return true;
    },
    closeFloating: (expectedSessionId) => {
      const state = get();
      if (
        state.floating.status === "closed" ||
        (expectedSessionId !== undefined &&
          state.floating.sessionId !== expectedSessionId)
      ) {
        return false;
      }
      set({
        floating: closed(),
        focusReturn: state.floating.descriptor.origin,
        focusReturnTarget: null,
      });
      return true;
    },
    dismissTop: () => {
      const state = get();
      if (state.floating.status === "open") {
        return state.closeFloating(state.floating.sessionId)
          ? { status: "dismissed", utility: "floating" }
          : { status: "none" };
      }
      if (state.modal.status === "open") {
        const result = state.closeModal(state.modal.sessionId, "user");
        if (result.status === "closed") {
          return { status: "dismissed", utility: "modal" };
        }
        if (result.status === "blocked") {
          return { status: "blocked", utility: "modal" };
        }
        return { status: "none" };
      }
      if (state.command.status === "open") {
        return state.closeCommand(state.command.sessionId)
          ? { status: "dismissed", utility: "command" }
          : { status: "none" };
      }
      if (state.inspector.status === "open") {
        return state.closeInspector(state.inspector.sessionId)
          ? { status: "dismissed", utility: "inspector" }
          : { status: "none" };
      }
      return { status: "none" };
    },
    clearFocusReturn: () => set({ focusReturn: null, focusReturnTarget: null }),
    reset: () =>
      set({
        inspector: closed(),
        modal: closed(),
        command: closed(),
        floating: closed(),
        focusReturn: null,
        focusReturnTarget: null,
        appearancePreview: null,
      }),
  }));
}

function inspectorFocusTarget(descriptor: InspectorDescriptor): string | null {
  switch (descriptor.kind) {
    case "device-detail":
      return `device:${descriptor.target.deviceId}:${descriptor.target.deviceGeneration}`;
    case "conversation-profile":
      return `conversation:${descriptor.target.peerAccountId}`;
    case "network-activity":
    case "messages-appearance":
      return null;
    case "space-settings":
      return `space-settings:${descriptor.target.spaceId}`;
    case "space-join-requests":
      return `space-join-requests:${descriptor.target.spaceId}`;
  }
}

function modalFocusTarget(descriptor: ModalDescriptor): string | null {
  switch (descriptor.kind) {
    case "profile-edit":
      return modalDescriptorRegistry[descriptor.kind].focusTarget(
        descriptor.target,
      );
    case "friend-request":
      return modalDescriptorRegistry[descriptor.kind].focusTarget(
        descriptor.target,
      );
    case "friend-code-qr":
      return modalDescriptorRegistry[descriptor.kind].focusTarget(
        descriptor.target,
      );
    case "pair-device":
      return modalDescriptorRegistry[descriptor.kind].focusTarget(
        descriptor.target,
      );
    case "enable-device-admin":
      return modalDescriptorRegistry[descriptor.kind].focusTarget(
        descriptor.target,
      );
    case "revoke-device":
      return modalDescriptorRegistry[descriptor.kind].focusTarget(
        descriptor.target,
      );
    case "clear-conversation":
      return modalDescriptorRegistry[descriptor.kind].focusTarget(
        descriptor.target,
      );
    case "block-contact":
      return modalDescriptorRegistry[descriptor.kind].focusTarget(
        descriptor.target,
      );
    case "delete-canvas":
      return modalDescriptorRegistry[descriptor.kind].focusTarget(
        descriptor.target,
      );
    case "canvas-create":
      return modalDescriptorRegistry[descriptor.kind].focusTarget(
        descriptor.target,
      );
    case "canvas-rename":
      return modalDescriptorRegistry[descriptor.kind].focusTarget(
        descriptor.target,
      );
    case "dock-folder-rename":
      return modalDescriptorRegistry[descriptor.kind].focusTarget(
        descriptor.target,
      );
    case "space-channel-create":
      return modalDescriptorRegistry[descriptor.kind].focusTarget(
        descriptor.target,
      );
    case "space-channel-edit":
      return modalDescriptorRegistry[descriptor.kind].focusTarget(
        descriptor.target,
      );
    case "space-channel-archive":
      return modalDescriptorRegistry[descriptor.kind].focusTarget(
        descriptor.target,
      );
    case "space-channel-assign-category":
      return modalDescriptorRegistry[descriptor.kind].focusTarget(
        descriptor.target,
      );
    case "space-category-create":
      return modalDescriptorRegistry[descriptor.kind].focusTarget(
        descriptor.target,
      );
    case "space-category-edit":
      return modalDescriptorRegistry[descriptor.kind].focusTarget(
        descriptor.target,
      );
    case "space-category-archive":
      return modalDescriptorRegistry[descriptor.kind].focusTarget(
        descriptor.target,
      );
    case "space-share-link":
      return modalDescriptorRegistry[descriptor.kind].focusTarget(
        descriptor.target,
      );
    case "space-join-link":
      return modalDescriptorRegistry[descriptor.kind].focusTarget(
        descriptor.target,
      );
    case "space-member-transfer-ownership":
    case "space-member-remove":
    case "space-member-ban":
      return modalDescriptorRegistry[descriptor.kind].focusTarget(
        descriptor.target,
      );
  }
}

export const utilityStore = createUtilityStore();

export function useUtilityStore<Selected>(
  selector: (state: UtilityState) => Selected,
): Selected {
  return useStore(utilityStore, selector);
}
