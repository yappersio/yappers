import { describe, expect, it } from "vitest";

import {
  createUtilityStore,
  inspectorDescriptorRegistry,
  isValidInspectorDescriptor,
  isValidModalDescriptor,
  modalDescriptorRegistry,
  type InspectorDescriptor,
  type ModalDescriptor,
} from "./utilityStore";

const activity: InspectorDescriptor = {
  kind: "network-activity",
  target: { scope: "recent" },
  origin: "activity-trigger",
};

const panelAppearance: InspectorDescriptor = {
  kind: "messages-appearance",
  target: {
    scope: "panel",
    accountId: "account-a",
    canvasId: "canvas-a",
    panelId: "panel-a",
  },
  origin: "messages-appearance-trigger",
};

const spaceSettings: InspectorDescriptor = {
  kind: "space-settings",
  target: { accountId: "account-a", spaceId: "space-a" },
  origin: "space-settings-trigger",
};

const spaceJoinRequests: InspectorDescriptor = {
  kind: "space-join-requests",
  target: { accountId: "account-a", spaceId: "space-a" },
  origin: "space-join-requests",
};

const profileModal: ModalDescriptor = {
  kind: "profile-edit",
  target: { accountId: "account-a" },
  origin: "profile-trigger",
};

const spaceModals = [
  {
    descriptor: {
      kind: "space-channel-create",
      target: {
        accountId: "account-a",
        spaceId: "space-a",
        baseRoomRevision: "7",
      },
      origin: "space-channel-create-trigger",
    },
    focusTarget: "space-channel-create:space-a",
  },
  {
    descriptor: {
      kind: "space-channel-edit",
      target: {
        accountId: "account-a",
        spaceId: "space-a",
        baseRoomRevision: "7",
        channelId: "channel-a",
      },
      origin: "space-channel-actions-trigger",
    },
    focusTarget: "space-channel:channel-a",
  },
  {
    descriptor: {
      kind: "space-channel-archive",
      target: {
        accountId: "account-a",
        spaceId: "space-a",
        baseRoomRevision: "7",
        channelId: "channel-a",
      },
      origin: "space-channel-actions-trigger",
    },
    focusTarget: "space-channel-create:space-a",
  },
  {
    descriptor: {
      kind: "space-channel-assign-category",
      target: {
        accountId: "account-a",
        spaceId: "space-a",
        baseRoomRevision: "7",
        channelId: "channel-a",
      },
      origin: "space-channel-actions-trigger",
    },
    focusTarget: "space-channel:channel-a",
  },
  {
    descriptor: {
      kind: "space-category-create",
      target: {
        accountId: "account-a",
        spaceId: "space-a",
        baseRoomRevision: "7",
      },
      origin: "space-category-create-trigger",
    },
    focusTarget: "space-category-create:space-a",
  },
  {
    descriptor: {
      kind: "space-category-edit",
      target: {
        accountId: "account-a",
        spaceId: "space-a",
        baseRoomRevision: "7",
        categoryId: "category-a",
      },
      origin: "space-category-actions-trigger",
    },
    focusTarget: "space-category:category-a",
  },
  {
    descriptor: {
      kind: "space-category-archive",
      target: {
        accountId: "account-a",
        spaceId: "space-a",
        baseRoomRevision: "7",
        categoryId: "category-a",
      },
      origin: "space-category-actions-trigger",
    },
    focusTarget: "space-category-create:space-a",
  },
  {
    descriptor: {
      kind: "space-share-link",
      target: {
        accountId: "account-a",
        spaceId: "space-a",
        baseRoomRevision: "7",
      },
      origin: "space-share-link-trigger",
    },
    focusTarget: "space-share-link:space-a",
  },
  {
    descriptor: {
      kind: "space-join-link",
      target: { accountId: "account-a" },
      origin: "space-join-link-trigger",
    },
    focusTarget: "space-join-link:account-a",
  },
  ...([
    "space-member-transfer-ownership",
    "space-member-remove",
    "space-member-ban",
  ] as const).map((kind) => ({
    descriptor: {
      kind,
      target: {
        accountId: "account-a",
        spaceId: "space-a",
        baseRoomRevision: "7",
        targetAccountId: "account-b",
      },
      origin: "space-member-actions-trigger" as const,
    },
    focusTarget: "space-member:account-b",
  })),
] as const satisfies ReadonlyArray<{
  descriptor: ModalDescriptor;
  focusTarget: string | null;
}>;

const canvasModals = [
  {
    descriptor: {
      kind: "canvas-create",
      target: { accountId: "account-a" },
      origin: "canvas-create-trigger",
    },
    focusTarget: null,
  },
  {
    descriptor: {
      kind: "canvas-rename",
      target: { accountId: "account-a", canvasId: "canvas-a" },
      origin: "canvas-actions-trigger",
    },
    focusTarget: "canvas:canvas-a",
  },
] as const satisfies ReadonlyArray<{
  descriptor: ModalDescriptor;
  focusTarget: string | null;
}>;

const dockFolderModals = [
  {
    descriptor: {
      kind: "dock-folder-rename",
      target: { accountId: "account-a", folderId: "folder-a" },
      origin: "dock-folder-actions-trigger",
    },
    focusTarget: "dock-folder:folder-a",
  },
] as const satisfies ReadonlyArray<{
  descriptor: ModalDescriptor;
  focusTarget: string | null;
}>;

const peopleModals = [
  {
    descriptor: {
      kind: "block-contact",
      target: { accountId: "account-a", peerAccountId: "account-b" },
      origin: "people-row-actions-trigger",
    },
    focusTarget: "person:account-b",
  },
] as const satisfies ReadonlyArray<{
  descriptor: ModalDescriptor;
  focusTarget: string | null;
}>;

const legacyModalDescriptors = [
  profileModal,
  {
    kind: "friend-request",
    target: { accountId: "account-a" },
    origin: "add-person-trigger",
  },
  {
    kind: "friend-request",
    target: { accountId: "account-a" },
    origin: "command-shortcut",
  },
  {
    kind: "friend-request",
    target: { accountId: "account-a" },
    origin: "route-fallback",
  },
  {
    kind: "friend-code-qr",
    target: { accountId: "account-a" },
    origin: "friend-code-qr-trigger",
  },
  {
    kind: "pair-device",
    target: { accountId: "account-a" },
    origin: "device-pair-trigger",
  },
  {
    kind: "enable-device-admin",
    target: { accountId: "account-a" },
    origin: "device-admin-trigger",
  },
  {
    kind: "revoke-device",
    target: { deviceId: "device-a", deviceGeneration: 1 },
    origin: "device-revoke-trigger",
  },
  {
    kind: "clear-conversation",
    target: { accountId: "account-a", peerAccountId: "account-b" },
    origin: "conversation-clear-trigger",
  },
  {
    kind: "delete-canvas",
    target: { accountId: "account-a", canvasId: "canvas-a" },
    origin: "canvas-delete-trigger",
  },
] as const satisfies ReadonlyArray<ModalDescriptor>;

describe("utility slot ownership", () => {
  it("registers every modal kind with its exact target and origin contract", () => {
    expect(Object.keys(modalDescriptorRegistry).sort()).toEqual([
      "block-contact",
      "canvas-create",
      "canvas-rename",
      "clear-conversation",
      "delete-canvas",
      "dock-folder-rename",
      "enable-device-admin",
      "friend-code-qr",
      "friend-request",
      "pair-device",
      "profile-edit",
      "revoke-device",
      "space-category-archive",
      "space-category-create",
      "space-category-edit",
      "space-channel-archive",
      "space-channel-assign-category",
      "space-channel-create",
      "space-channel-edit",
      "space-join-link",
      "space-member-ban",
      "space-member-remove",
      "space-member-transfer-ownership",
      "space-share-link",
    ]);
  });

  it.each([
    ...spaceModals,
    ...canvasModals,
    ...dockFolderModals,
    ...peopleModals,
  ])(
    "keeps $descriptor.kind JSON-safe, exclusive, and exactly focus-targeted",
    ({ descriptor, focusTarget }) => {
      const store = createUtilityStore();

      expect(store.getState().openModal(descriptor)).toBe(true);
      const open = store.getState().modal;
      if (open.status !== "open") throw new Error("Space modal missing");
      expect(JSON.parse(JSON.stringify(open))).toEqual(open);
      expect(store.getState().openModal(profileModal)).toBe(false);
      expect(store.getState().modal).toEqual(open);

      expect(store.getState().closeModal(open.sessionId, "user")).toEqual({
        status: "closed",
        reason: "user",
      });
      expect(store.getState().focusReturn).toBe(descriptor.origin);
      expect(store.getState().focusReturnTarget).toBe(focusTarget);
    },
  );

  it.each(legacyModalDescriptors)(
    "keeps legitimate legacy $kind openings valid",
    (descriptor) => {
      const store = createUtilityStore();

      expect(isValidModalDescriptor(descriptor)).toBe(true);
      expect(store.getState().openModal(descriptor)).toBe(true);
    },
  );

  it("rejects unknown, malformed, or mis-originated modal descriptors", () => {
    const malformed = {
      kind: "space-channel-assign-category",
      target: {
        accountId: "account-a",
        spaceId: "space-a",
        baseRoomRevision: "7",
        channelId: "channel-a",
        categoryId: "category-a",
      },
      origin: "space-channel-actions-trigger",
    } as unknown as ModalDescriptor;
    const wrongOrigin = {
      kind: "space-channel-assign-category",
      target: {
        accountId: "account-a",
        spaceId: "space-a",
        baseRoomRevision: "7",
        channelId: "channel-a",
      },
      origin: "space-category-actions-trigger",
    } as unknown as ModalDescriptor;
    const invalidDescriptors: unknown[] = [
      null,
      undefined,
      "profile-edit",
      [],
      {},
      { kind: "profile-edit", target: null, origin: "profile-trigger" },
      malformed,
      wrongOrigin,
      {
        kind: "space-member-remove",
        target: {
          accountId: "account-a",
          spaceId: "space-a",
          baseRoomRevision: "7",
        },
        origin: "space-member-actions-trigger",
      },
      {
        kind: "space-member-remove",
        target: {
          accountId: "account-a",
          spaceId: "space-a",
          baseRoomRevision: "7",
          targetAccountId: "account-b",
          operationId: "not-session-state",
        },
        origin: "space-member-actions-trigger",
      },
      {
        kind: "space-member-remove",
        target: {
          accountId: "account-a",
          spaceId: "space-a",
          baseRoomRevision: "7",
          targetAccountId: "account-b",
        },
        origin: "space-channel-actions-trigger",
      },
      {
        kind: "canvas-create",
        target: { accountId: "account-a", canvasId: "canvas-a" },
        origin: "canvas-create-trigger",
      },
      {
        kind: "canvas-rename",
        target: { accountId: "account-a", canvasId: "canvas-a" },
        origin: "canvas-create-trigger",
      },
      {
        kind: "dock-folder-rename",
        target: { accountId: "account-a", folderId: "folder-a" },
        origin: "canvas-actions-trigger",
      },
      {
        kind: "dock-folder-rename",
        target: { accountId: "account-a", folderId: "folder-a", extra: true },
        origin: "dock-folder-actions-trigger",
      },
      {
        kind: "space-share-link",
        target: {
          accountId: "account-a",
          spaceId: "space-a",
          baseRoomRevision: "7",
          linkText: "hubspace1:secret",
        },
        origin: "space-share-link-trigger",
      },
      {
        kind: "space-join-link",
        target: {
          accountId: "account-a",
          linkText: "hubspace1:secret",
        },
        origin: "space-join-link-trigger",
      },
      {
        kind: "unknown-modal",
        target: { accountId: "account-a" },
        origin: "profile-trigger",
      },
      {
        kind: "profile-edit",
        target: { accountId: "account-a" },
        origin: "unknown-origin",
      },
      {
        kind: "profile-edit",
        target: { accountId: "account-a" },
        origin: "profile-trigger",
        callback: () => undefined,
      },
    ];

    for (const descriptor of invalidDescriptors) {
      const store = createUtilityStore();
      expect(isValidModalDescriptor(descriptor)).toBe(false);
      expect(store.getState().openModal(descriptor as ModalDescriptor)).toBe(
        false,
      );
      expect(store.getState().modal).toEqual({ status: "closed" });
    }
  });

  it("rejects a stale Space modal session after another target opens", () => {
    const store = createUtilityStore();
    store.getState().openModal(spaceModals[0].descriptor);
    const first = store.getState().modal;
    if (first.status !== "open") throw new Error("first Space modal missing");
    store.getState().closeModal(first.sessionId, "completed");
    store.getState().openModal(spaceModals[1].descriptor);
    const replacement = store.getState().modal;

    expect(store.getState().closeModal(first.sessionId, "completed")).toEqual({
      status: "stale-or-absent",
    });
    expect(store.getState().modal).toEqual(replacement);
  });

  it("rejects a stale Canvas modal session after a replacement opens", () => {
    const store = createUtilityStore();
    store.getState().openModal(canvasModals[1].descriptor);
    const first = store.getState().modal;
    if (first.status !== "open") throw new Error("first Canvas modal missing");
    store.getState().closeModal(first.sessionId, "invalid-target-or-system");
    store.getState().openModal(canvasModals[0].descriptor);
    const replacement = store.getState().modal;

    expect(store.getState().closeModal(first.sessionId, "completed")).toEqual({
      status: "stale-or-absent",
    });
    expect(store.getState().modal).toEqual(replacement);
  });

  it("rejects a stale Dock folder session after a replacement opens", () => {
    const store = createUtilityStore();
    store.getState().openModal(dockFolderModals[0].descriptor);
    const first = store.getState().modal;
    if (first.status !== "open") throw new Error("first Dock modal missing");
    store.getState().closeModal(first.sessionId, "invalid-target-or-system");
    store.getState().openModal(profileModal);
    const replacement = store.getState().modal;

    expect(store.getState().closeModal(first.sessionId, "completed")).toEqual({
      status: "stale-or-absent",
    });
    expect(store.getState().modal).toEqual(replacement);
  });

  it("rejects a stale assignment session without replacing its successor", () => {
    const store = createUtilityStore();
    const assignment = spaceModals[3].descriptor;
    expect(store.getState().openModal(assignment)).toBe(true);
    const first = store.getState().modal;
    if (first.status !== "open") throw new Error("assignment modal missing");
    expect(store.getState().closeModal(first.sessionId, "completed")).toEqual({
      status: "closed",
      reason: "completed",
    });

    expect(store.getState().openModal(profileModal)).toBe(true);
    const successor = store.getState().modal;
    if (successor.status !== "open") throw new Error("successor modal missing");
    expect(successor.sessionId).toBeGreaterThan(first.sessionId);
    expect(store.getState().closeModal(first.sessionId, "completed")).toEqual({
      status: "stale-or-absent",
    });
    expect(store.getState().modal).toEqual(successor);
  });

  it("binds appearance preview to target, session, and generation", () => {
    const store = createUtilityStore();
    store.getState().openInspector(panelAppearance);
    const first = store.getState().inspector;
    if (first.status !== "open") throw new Error("inspector missing");
    expect(
      store.getState().previewAppearance({
        ownerSessionId: first.sessionId,
        generation: 2,
        target: panelAppearance.target,
        appearance: { panelRadius: 12 },
      }),
    ).toBe(true);
    expect(
      store.getState().previewAppearance({
        ownerSessionId: first.sessionId,
        generation: 1,
        target: panelAppearance.target,
        appearance: { panelRadius: 4 },
      }),
    ).toBe(false);

    store.getState().openInspector({
      kind: "messages-appearance",
      target: {
        scope: "panel",
        accountId: "account-a",
        canvasId: "canvas-a",
        panelId: "panel-b",
      },
      origin: "messages-appearance-trigger",
    });
    expect(store.getState().appearancePreview).toBeNull();
    expect(
      store.getState().previewAppearance({
        ownerSessionId: first.sessionId,
        generation: 3,
        target: panelAppearance.target,
        appearance: { panelRadius: 8 },
      }),
    ).toBe(false);
  });

  it("keeps the same inspector session for the same target", () => {
    const store = createUtilityStore();
    store.getState().openInspector(activity);
    const first = store.getState().inspector;
    store.getState().openInspector(activity);
    expect(store.getState().inspector).toEqual(first);
  });

  it("validates and restores the exact Space settings target", () => {
    const store = createUtilityStore();
    expect(isValidInspectorDescriptor(spaceSettings)).toBe(true);
    expect(store.getState().openInspector(spaceSettings)).toBe(true);
    expect(store.getState().closeInspector()).toBe(true);
    expect(store.getState().focusReturn).toBe(spaceSettings.origin);
    expect(store.getState().focusReturnTarget).toBe("space-settings:space-a");
  });

  it("validates and restores the exact Space join-request target", () => {
    const store = createUtilityStore();
    expect(isValidInspectorDescriptor(spaceJoinRequests)).toBe(true);
    expect(store.getState().openInspector(spaceJoinRequests)).toBe(true);
    expect(store.getState().closeInspector()).toBe(true);
    expect(store.getState().focusReturn).toBe(spaceJoinRequests.origin);
    expect(store.getState().focusReturnTarget).toBe(
      "space-join-requests:space-a",
    );
  });

  it("accepts every live inspector kind and origin pair", () => {
    const descriptors = [
      activity,
      {
        kind: "device-detail",
        target: { deviceId: "device-a", deviceGeneration: 1 },
        origin: "device-trigger",
      },
      {
        kind: "device-detail",
        target: { deviceId: "device-a", deviceGeneration: 1 },
        origin: "command-shortcut",
      },
      {
        kind: "conversation-profile",
        target: { accountId: "account-a", peerAccountId: "account-b" },
        origin: "conversation-profile-trigger",
      },
      {
        kind: "conversation-profile",
        target: { accountId: "account-a", peerAccountId: "account-b" },
        origin: "command-shortcut",
      },
      {
        kind: "conversation-profile",
        target: { accountId: "account-a", peerAccountId: "account-b" },
        origin: "route-fallback",
      },
      panelAppearance,
      spaceSettings,
      spaceJoinRequests,
    ] as const satisfies readonly InspectorDescriptor[];

    expect(Object.keys(inspectorDescriptorRegistry).sort()).toEqual([
      "conversation-profile",
      "device-detail",
      "messages-appearance",
      "network-activity",
      "space-join-requests",
      "space-settings",
    ]);
    for (const descriptor of descriptors) {
      expect(isValidInspectorDescriptor(descriptor)).toBe(true);
    }
  });

  it("rejects malformed and prototype-backed inspector descriptors", () => {
    const store = createUtilityStore();
    const inheritedTarget = Object.create({
      accountId: "account-a",
      spaceId: "space-a",
    });
    const invalid = [
      {
        kind: "space-settings",
        target: inheritedTarget,
        origin: "space-settings-trigger",
      },
      {
        kind: "space-settings",
        target: { accountId: "account-a", spaceId: "space-a", extra: true },
        origin: "space-settings-trigger",
      },
      {
        kind: "space-settings",
        target: { accountId: "account-a", spaceId: "space-a" },
        origin: "space-share-link-trigger",
      },
    ];
    for (const descriptor of invalid) {
      expect(isValidInspectorDescriptor(descriptor)).toBe(false);
      expect(
        store.getState().openInspector(descriptor as InspectorDescriptor),
      ).toBe(false);
    }
    expect(store.getState().inspector.status).toBe("closed");
  });

  it("rejects a malformed toggle before comparing its target", () => {
    const store = createUtilityStore();
    expect(store.getState().openInspector(spaceSettings)).toBe(true);
    const open = store.getState().inspector;

    expect(
      store.getState().toggleInspector({
        ...spaceSettings,
        origin: "space-share-link-trigger",
      } as unknown as InspectorDescriptor),
    ).toBe(false);
    expect(store.getState().inspector).toEqual(open);
  });

  it("retargets one inspector host with a new session", () => {
    const store = createUtilityStore();
    store.getState().openInspector({
      kind: "device-detail",
      target: { deviceId: "device-a", deviceGeneration: 1 },
      origin: "device-trigger",
    });
    const first = store.getState().inspector;
    expect(first.status).toBe("open");

    store.getState().openInspector({
      kind: "device-detail",
      target: { deviceId: "device-b", deviceGeneration: 2 },
      origin: "device-trigger",
    });
    const second = store.getState().inspector;
    expect(second.status).toBe("open");
    if (first.status === "open" && second.status === "open") {
      expect(second.sessionId).toBeGreaterThan(first.sessionId);
      expect(second.descriptor.target).toEqual({
        deviceId: "device-b",
        deviceGeneration: 2,
      });
    }
  });

  it("remembers the exact entity target for focus restoration", () => {
    const store = createUtilityStore();
    store.getState().openInspector({
      kind: "device-detail",
      target: { deviceId: "device-b", deviceGeneration: 2 },
      origin: "device-trigger",
    });
    store.getState().closeInspector();
    expect(store.getState().focusReturn).toBe("device-trigger");
    expect(store.getState().focusReturnTarget).toBe("device:device-b:2");
    store.getState().clearFocusReturn();
    expect(store.getState().focusReturnTarget).toBeNull();
  });

  it("replaces a different inspector kind in the same slot", () => {
    const store = createUtilityStore();
    store.getState().openInspector(activity);
    store.getState().openInspector({
      kind: "device-detail",
      target: { deviceId: "device-a", deviceGeneration: 1 },
      origin: "device-trigger",
    });
    expect(store.getState().inspector).toMatchObject({
      status: "open",
      descriptor: { kind: "device-detail" },
    });
  });

  it("gives a blocking modal precedence over root utilities", () => {
    const store = createUtilityStore();
    store.getState().openInspector(activity);
    const inspector = store.getState().inspector;
    if (inspector.status !== "open") throw new Error("inspector missing");
    store.getState().openFloating({
      kind: "inspector-help",
      target: { inspectorKind: "network-activity" },
      ownerSessionId: inspector.sessionId,
      origin: "inspector-help-trigger",
    });
    store.getState().openModal({
      kind: "profile-edit",
      target: { accountId: "account-a" },
      origin: "profile-trigger",
    });

    expect(store.getState().modal.status).toBe("open");
    expect(store.getState().inspector.status).toBe("closed");
    expect(store.getState().floating.status).toBe("closed");
    expect(store.getState().openInspector(activity)).toBe(false);
    expect(
      store.getState().openCommand({
        kind: "command",
        target: { scope: "global" },
        origin: "route-fallback",
      }),
    ).toBe(false);
  });

  it("does not replace an open blocking modal", () => {
    const store = createUtilityStore();
    expect(
      store.getState().openModal({
        kind: "profile-edit",
        target: { accountId: "account-a" },
        origin: "profile-trigger",
      }),
    ).toBe(true);
    const first = store.getState().modal;
    expect(
      store.getState().openModal({
        kind: "friend-request",
        target: { accountId: "account-a" },
        origin: "add-person-trigger",
      }),
    ).toBe(false);
    expect(store.getState().modal).toEqual(first);
  });

  it("owns one command slot and dismisses it as a root utility", () => {
    const store = createUtilityStore();
    store.getState().openInspector(activity);
    expect(
      store.getState().openCommand({
        kind: "command",
        target: { scope: "global" },
        origin: "route-fallback",
      }),
    ).toBe(true);
    expect(store.getState().inspector.status).toBe("closed");
    expect(store.getState().command.status).toBe("open");
    const command = store.getState().command;
    if (command.status !== "open") throw new Error("command missing");
    expect(
      store.getState().updateCommandQuery(command.sessionId, "alice"),
    ).toBe(true);
    expect(
      store.getState().selectCommandResult(command.sessionId, "message:alice"),
    ).toBe(true);
    expect(store.getState().command).toMatchObject({
      query: "alice",
      selectedResultId: "message:alice",
      requestGeneration: 1,
    });
    expect(store.getState().dismissTop()).toEqual({
      status: "dismissed",
      utility: "command",
    });
    expect(store.getState().command.status).toBe("closed");
  });

  it("rejects stale command session updates and bounds query text", () => {
    const store = createUtilityStore();
    store.getState().openCommand({
      kind: "command",
      target: { scope: "global" },
      origin: "command-shortcut",
    });
    const command = store.getState().command;
    if (command.status !== "open") throw new Error("command missing");
    expect(
      store.getState().updateCommandQuery(command.sessionId, "x".repeat(200)),
    ).toBe(true);
    const updated = store.getState().command;
    expect(updated.status === "open" ? updated.query.length : 0).toBe(160);
    store.getState().closeCommand(command.sessionId);
    expect(
      store.getState().updateCommandQuery(command.sessionId, "stale"),
    ).toBe(false);
  });

  it("dismisses child before its root utility", () => {
    const store = createUtilityStore();
    store.getState().openInspector(activity);
    const inspector = store.getState().inspector;
    if (inspector.status !== "open") throw new Error("inspector missing");
    store.getState().openFloating({
      kind: "inspector-help",
      target: { inspectorKind: "network-activity" },
      ownerSessionId: inspector.sessionId,
      origin: "inspector-help-trigger",
    });

    expect(store.getState().dismissTop()).toEqual({
      status: "dismissed",
      utility: "floating",
    });
    expect(store.getState().inspector.status).toBe("open");
    expect(store.getState().dismissTop()).toEqual({
      status: "dismissed",
      utility: "inspector",
    });
    expect(store.getState().dismissTop()).toEqual({ status: "none" });
  });

  it("closes an unlocked modal once through the user contract", () => {
    const store = createUtilityStore();
    store.getState().openModal(profileModal);
    const modal = store.getState().modal;
    if (modal.status !== "open") throw new Error("modal missing");

    expect(store.getState().closeModal(modal.sessionId, "user")).toEqual({
      status: "closed",
      reason: "user",
    });
    expect(store.getState().closeModal(modal.sessionId, "user")).toEqual({
      status: "stale-or-absent",
    });
    expect(store.getState().focusReturn).toBe("profile-trigger");
  });

  it("blocks user dismissal while the exact modal session is locked", () => {
    const store = createUtilityStore();
    store.getState().openModal(profileModal);
    const modal = store.getState().modal;
    if (modal.status !== "open") throw new Error("modal missing");

    expect(
      store.getState().setModalDismissBlocked(modal.sessionId, true),
    ).toEqual({ status: "updated", dismissBlocked: true });
    expect(store.getState().closeModal(modal.sessionId, "user")).toEqual({
      status: "blocked",
      reason: "dismiss-blocked",
    });
    expect(store.getState().dismissTop()).toEqual({
      status: "blocked",
      utility: "modal",
    });
    expect(store.getState().modal).toMatchObject({
      status: "open",
      sessionId: modal.sessionId,
      dismissBlocked: true,
    });
    expect(store.getState().focusReturn).toBeNull();
  });

  it.each(["completed", "invalid-target-or-system"] as const)(
    "allows privileged %s close for the exact locked session",
    (reason) => {
      const store = createUtilityStore();
      store.getState().openModal(profileModal);
      const modal = store.getState().modal;
      if (modal.status !== "open") throw new Error("modal missing");
      store.getState().setModalDismissBlocked(modal.sessionId, true);

      expect(store.getState().closeModal(modal.sessionId, reason)).toEqual({
        status: "closed",
        reason,
      });
      expect(store.getState().modal.status).toBe("closed");
    },
  );

  it("rejects stale locks and closes after a replacement race", () => {
    const store = createUtilityStore();
    store.getState().openModal(profileModal);
    const first = store.getState().modal;
    if (first.status !== "open") throw new Error("first modal missing");
    store.getState().setModalDismissBlocked(first.sessionId, true);
    store.getState().closeModal(first.sessionId, "invalid-target-or-system");

    store.getState().openModal({
      kind: "friend-request",
      target: { accountId: "account-b" },
      origin: "add-person-trigger",
    });
    const replacement = store.getState().modal;
    if (replacement.status !== "open") {
      throw new Error("replacement modal missing");
    }

    expect(
      store.getState().setModalDismissBlocked(first.sessionId, false),
    ).toEqual({ status: "stale-or-absent" });
    expect(
      store.getState().setModalDismissBlocked(first.sessionId, true),
    ).toEqual({ status: "stale-or-absent" });
    expect(store.getState().closeModal(first.sessionId, "completed")).toEqual({
      status: "stale-or-absent",
    });
    expect(store.getState().modal).toMatchObject({
      status: "open",
      sessionId: replacement.sessionId,
      dismissBlocked: false,
    });
  });

  it("reset clears a modal lock without reviving its session", () => {
    const store = createUtilityStore();
    store.getState().openModal(profileModal);
    const first = store.getState().modal;
    if (first.status !== "open") throw new Error("modal missing");
    store.getState().setModalDismissBlocked(first.sessionId, true);

    store.getState().reset();

    expect(store.getState().modal).toEqual({ status: "closed" });
    expect(
      store.getState().setModalDismissBlocked(first.sessionId, false),
    ).toEqual({ status: "stale-or-absent" });
    store.getState().openModal(profileModal);
    expect(store.getState().modal).toMatchObject({
      status: "open",
      dismissBlocked: false,
    });
  });

  it("rejects stale owner and stale close generations", () => {
    const store = createUtilityStore();
    store.getState().openInspector(activity);
    const first = store.getState().inspector;
    if (first.status !== "open") throw new Error("inspector missing");
    store.getState().openInspector({
      kind: "device-detail",
      target: { deviceId: "device-a", deviceGeneration: 1 },
      origin: "device-trigger",
    });

    expect(store.getState().closeInspector(first.sessionId)).toBe(false);
    expect(
      store.getState().openFloating({
        kind: "inspector-help",
        target: { inspectorKind: "network-activity" },
        ownerSessionId: first.sessionId,
        origin: "inspector-help-trigger",
      }),
    ).toBe(false);
    expect(store.getState().inspector.status).toBe("open");
  });

  it("keeps only ids and typed descriptors in session state", () => {
    const store = createUtilityStore();
    store.getState().openModal({
      kind: "profile-edit",
      target: { accountId: "account-a" },
      origin: "profile-trigger",
    });
    expect(JSON.parse(JSON.stringify(store.getState().modal))).toEqual(
      store.getState().modal,
    );
    expect(JSON.stringify(store.getState().modal)).not.toContain("contacts");
    expect(JSON.stringify(store.getState().modal)).not.toContain("devices");
    store.getState().openModal({
      kind: "friend-code-qr",
      target: { accountId: "account-a" },
      origin: "friend-code-qr-trigger",
    });
    expect(JSON.stringify(store.getState().modal)).not.toContain(
      "friendInvite",
    );
    expect(JSON.stringify(store.getState().modal)).not.toContain("hub1");
  });
});
