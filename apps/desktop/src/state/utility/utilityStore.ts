import { useStore } from "zustand";
import { createStore, type StoreApi } from "zustand/vanilla";
import type {
  AppearanceConfig,
  AppearanceOverrides,
  MessagesAppearanceTarget,
} from "../layout/appearanceSchema";
import { sameMessagesAppearanceTarget } from "../layout/appearanceSchema";

export type FocusOrigin =
  | "activity-trigger"
  | "profile-trigger"
  | "add-person-trigger"
  | "friend-code-qr-trigger"
  | "device-trigger"
  | "device-pair-trigger"
  | "device-admin-trigger"
  | "device-revoke-trigger"
  | "conversation-profile-trigger"
  | "conversation-clear-trigger"
  | "canvas-delete-trigger"
  | "space-channel-create-trigger"
  | "space-channel-actions-trigger"
  | "space-category-create-trigger"
  | "space-category-actions-trigger"
  | "messages-appearance-trigger"
  | "command-shortcut"
  | "inspector-help-trigger"
  | "route-fallback";

export type InspectorDescriptor =
  | {
      kind: "network-activity";
      target: { scope: "recent" };
      origin: FocusOrigin;
    }
  | {
      kind: "device-detail";
      target: { deviceId: string; deviceGeneration: number };
      origin: FocusOrigin;
    }
  | {
      kind: "conversation-profile";
      target: { accountId: string; peerAccountId: string };
      origin: FocusOrigin;
    }
  | {
      kind: "messages-appearance";
      target: MessagesAppearanceTarget;
      origin: FocusOrigin;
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
    };

interface SpaceModalTarget {
  accountId: string;
  spaceId: string;
  baseRoomRevision: string;
}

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

export type DismissedUtility =
  | "floating"
  | "modal"
  | "command"
  | "inspector";

export type ModalCloseReason =
  | "user"
  | "completed"
  | "invalid-target-or-system";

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
  closeModal(
    sessionId: number,
    reason: ModalCloseReason,
  ): ModalCloseResult;
  openCommand(descriptor: CommandDescriptor): boolean;
  updateCommandQuery(sessionId: number, query: string): boolean;
  selectCommandResult(
    sessionId: number,
    resultId: string | null,
  ): boolean;
  closeCommand(sessionId?: number): boolean;
  openFloating(descriptor: FloatingDescriptor): boolean;
  closeFloating(sessionId?: number): boolean;
  dismissTop(): DismissTopResult;
  clearFocusReturn(): void;
  reset(): void;
}

export type UtilityStore = StoreApi<UtilityState>;

const closed = (): ClosedSlot => ({ status: "closed" });

function sameInspector(
  current: InspectorDescriptor,
  next: InspectorDescriptor,
): boolean {
  if (current.kind !== next.kind) return false;
  switch (current.kind) {
    case "network-activity":
      return next.kind === current.kind && current.target.scope === next.target.scope;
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
      if (state.modal.status === "open") return false;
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
        focusReturnTarget: inspectorFocusTarget(
          state.inspector.descriptor,
        ),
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
      if (get().modal.status === "open") return false;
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
    clearFocusReturn: () =>
      set({ focusReturn: null, focusReturnTarget: null }),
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

function inspectorFocusTarget(
  descriptor: InspectorDescriptor,
): string | null {
  switch (descriptor.kind) {
    case "device-detail":
      return `device:${descriptor.target.deviceId}:${descriptor.target.deviceGeneration}`;
    case "conversation-profile":
      return `conversation:${descriptor.target.peerAccountId}`;
    case "network-activity":
    case "messages-appearance":
      return null;
  }
}

function modalFocusTarget(descriptor: ModalDescriptor): string | null {
  switch (descriptor.kind) {
    case "revoke-device":
      return `device:${descriptor.target.deviceId}:${descriptor.target.deviceGeneration}`;
    case "clear-conversation":
      return `conversation:${descriptor.target.peerAccountId}`;
    case "delete-canvas":
      return `canvas:${descriptor.target.canvasId}`;
    case "space-channel-create":
      return `space-channel-create:${descriptor.target.spaceId}`;
    case "space-channel-edit":
    case "space-channel-archive":
      return `space-channel:${descriptor.target.channelId}`;
    case "space-category-create":
      return `space-category-create:${descriptor.target.spaceId}`;
    case "space-category-edit":
    case "space-category-archive":
      return `space-category:${descriptor.target.categoryId}`;
    case "profile-edit":
    case "friend-request":
    case "friend-code-qr":
    case "pair-device":
    case "enable-device-admin":
      return null;
  }
}

export const utilityStore = createUtilityStore();

export function useUtilityStore<Selected>(
  selector: (state: UtilityState) => Selected,
): Selected {
  return useStore(utilityStore, selector);
}
