import { platformVaultErrorMessage } from "./feedback";

export const messagesMessages = {
  routeTitle: "Messages",
  classicTitle: "Classic",
  views: "Message views",
  canvasTitle: "Canvas",
  createCanvas: "Create Canvas",
  createCanvasTitle: "Create Canvas",
  create: "Create",
  canvasName: "Canvas name",
  canvasNamePlaceholder: "Name this Canvas",
  canvasNameInvalid: "Enter a short Canvas name without control characters.",
  canvasCreateFailed: "Canvas could not be created on this device.",
  renameCanvas: "Rename Canvas",
  renameCanvasTitle: "Rename Canvas",
  canvasRenameFailed: "Canvas name could not be saved on this device.",
  canvasModalUnavailable:
    "Canvas layout is no longer available. Close this dialog and try again.",
  saveCanvasName: "Save name",
  canvasViewActions: (name: string) => `Actions for ${name}`,
  moveCanvasBackward: "Move Canvas backward",
  moveCanvasForward: "Move Canvas forward",
  deleteCanvas: "Delete Canvas",
  moreCanvases: "More Canvases",
  searchCanvases: "Search Canvases",
  noMatchingCanvases: "No matching Canvases.",
  canvasBlankTitle: "This Canvas is blank",
  canvasBlankDetail: "Add a conversation panel to build this local view.",
  canvasBlankBoundary:
    "Canvas layout is presentation stored on this device. It does not change message history.",
  canvasActions: "Canvas panel actions",
  manageCanvasPanels: "Manage Canvas panels",
  canvasWorkspace: (name: string) => `${name} Canvas workspace`,
  compactPanelSwitcher: "Canvas panel",
  conversationPanel: "Conversation",
  addPanel: "Add panel",
  allConversationsOpen: "Every accepted conversation is already open here.",
  replaceFocusedPanel: "Replace focused panel",
  splitPanelLeft: "Split left",
  splitPanelRight: "Split right",
  splitPanelAbove: "Split above",
  splitPanelBelow: "Split below",
  splitPanelWith: (edge: "left" | "right" | "above" | "below", name: string) =>
    `Split ${edge} with ${name}`,
  focusPanel: (name: string) => `Focus ${name} panel`,
  panelActions: (name: string) => `Actions for ${name} panel`,
  movePanelLeft: "Move panel left",
  movePanelRight: "Move panel right",
  movePanelAbove: "Move panel above",
  movePanelBelow: "Move panel below",
  swapWithFocused: "Swap with focused panel",
  equalizePanels: "Equalize panels",
  closePanel: "Close panel",
  canvasConstraintRejected:
    "That layout would make a conversation unreadable. The Canvas was not changed.",
  dragPanel: (name: string) => `Drag ${name} panel`,
  dragStarted: (name: string) => `Dragging ${name} panel.`,
  dragInvalid: "No valid Canvas drop target.",
  dragTargetCenter: (_panelId: string) => "Swap with the target panel.",
  dragTargetEdge: (
    edge: "left" | "right" | "above" | "below",
    _panelId: string,
  ) =>
    `Move panel ${
      edge === "left" || edge === "right" ? `to the ${edge} of` : edge
    } the target panel.`,
  dragTargetOuterEdge: (edge: "left" | "right" | "above" | "below") =>
    `Move panel to the Canvas ${edge} edge.`,
  dragCommitted: "Panel move committed.",
  dragCancelled: "Panel move cancelled. The committed layout was restored.",
  resizePanels: "Resize adjacent Canvas panels",
  resizePanelValue: (value: string) => `Divider at ${value}`,
  resizeStarted: "Resizing adjacent Canvas panels.",
  resizeCancelled:
    "Canvas resize cancelled. The committed proportions were restored.",
  resizeCommitted: "Canvas panel proportions updated.",
  canvasCommitFailed:
    "Canvas layout could not be saved. The committed layout was restored.",
  appearanceEyebrow: "Local presentation",
  appearanceTitle: "Messages appearance",
  appearanceClose: "Close Messages appearance",
  appearanceDefaultsTarget: "Messages defaults",
  appearanceClassicTarget: "Classic view",
  appearanceCanvasTarget: (name: string) => `${name} Canvas`,
  appearancePanelTarget: "Conversation panel",
  appearanceMaterial: "Material",
  appearanceSolid: "Solid",
  appearanceSoftGlass: "Soft glass",
  appearanceBackground: "Background",
  appearanceBackgroundNone: "None",
  appearanceBackgroundCanvas: "Canvas",
  appearanceBackgroundMuted: "Muted",
  appearanceBackgroundAccent: "Accent",
  appearanceManagedImage: "Managed image",
  appearanceSurfaceOpacity: "Surface opacity",
  appearanceFrameStrength: "Frame strength",
  appearanceFrameTint: "Frame tint",
  appearancePanelRadius: "Panel radius",
  appearanceIncomingBubble: "Incoming bubble",
  appearanceOutgoingBubble: "Outgoing bubble",
  appearanceBubbleRadius: "Bubble radius",
  appearanceNeutral: "Neutral",
  appearanceSoft: "Soft",
  appearanceAccent: "Accent",
  appearanceUndo: "Undo",
  appearanceResetPanel: "Reset to Canvas style",
  appearanceApplyCanvas: "Apply to Canvas",
  appearanceOpenCanvas: "Customize Canvas appearance",
  appearanceOpenClassic: "Customize Classic appearance",
  appearanceOpenPanel: (name: string) => `Customize ${name} panel`,
  appearanceImportBackground: "Import local background image",
  appearanceChooseBackground: "Choose JPEG, PNG, or WebP",
  appearanceImportingBackground: "Processing local image",
  appearanceImportError: (
    error:
      | "unsupported-type"
      | "source-too-large"
      | "decode-failed"
      | "decode-timeout"
      | "dimensions-too-large"
      | "output-too-large"
      | "storage-failed",
  ) => {
    switch (error) {
      case "unsupported-type":
        return "Choose a JPEG, PNG, or WebP image.";
      case "source-too-large":
        return "The selected image is too large.";
      case "decode-timeout":
        return "The selected image took too long to decode.";
      case "dimensions-too-large":
        return "The selected image dimensions are too large.";
      case "output-too-large":
        return "The optimized image is still too large.";
      case "storage-failed":
        return "The processed image could not be stored on this device.";
      case "decode-failed":
        return "The selected image could not be decoded.";
    }
  },
  appearanceImageFit: "Image fit",
  appearanceImageCover: "Cover",
  appearanceImageContain: "Contain",
  appearanceImagePositionX: "Horizontal position",
  appearanceImagePositionY: "Vertical position",
  appearanceImageDim: "Readability dim",
  appearanceImageBlur: "Background blur",
  appearanceImageTint: "Readability tint",
  appearanceImageTintNone: "None",
  appearanceImageTintDark: "Dark",
  appearanceImageTintLight: "Light",
  appearanceBackgroundLoading: "Loading managed background",
  appearanceBackgroundUnavailable:
    "This managed background is missing or could not be read.",
  appearanceRemoveBackground: "Remove unavailable background",
  deleteCanvasTitle: "Delete this Canvas?",
  deleteCanvasDetail:
    "This removes the Canvas layout and its local presentation settings.",
  deleteCanvasBoundary: "Messages and conversation history are not deleted.",
  confirmDeleteCanvas: "Delete Canvas",
  retryDeleteCanvas: "Retry deleting Canvas",
  deleteCanvasFailed: (
    code: "ui_layout_write_failed" | "ui_layout_delete_unavailable",
  ) =>
    code === "ui_layout_write_failed"
      ? "Canvas could not be deleted from local layout storage. Try again."
      : "Canvas deletion is no longer available. Close this dialog and try again.",
  choosePerson: "Choose an accepted person",
  choosePersonDetail:
    "Private conversations are available only for accepted relationships.",
  noAcceptedPeople: "No accepted people are available.",
  openConversation: (name: string) => `Open conversation with ${name}`,
  conversationWith: (name: string) => `Conversation with ${name}`,
  openProfile: (name: string) => `Open ${name}'s profile`,
  timeline: "Conversation history on this device",
  loadingHistory: "Loading conversation history",
  loadingOlder: "Loading older messages",
  loadOlder: "Load older messages",
  retryOlder: "Retry older messages",
  olderFailed: (code: string) =>
    platformVaultErrorMessage(code) ??
    "Older messages could not be loaded. Try again.",
  emptyHistory: "No messages in this device's history.",
  historyFailed: (code: string) =>
    platformVaultErrorMessage(code) ??
    "Conversation history could not be loaded on this device.",
  historyRefreshFailed: (code: string) =>
    platformVaultErrorMessage(code) ??
    "New history could not be refreshed. Existing messages remain available.",
  retryHistory: "Retry history",
  sentAt: (time: string) => `Sent at ${time}`,
  jumpToNew: (count: number) =>
    `${count} new ${count === 1 ? "message" : "messages"} · Jump`,
  readOnThisDevice: (archiveSeq: string) =>
    `Read on this device through archive sequence ${archiveSeq}.`,
  messageDraft: "Message draft",
  composerPlaceholder: "Write a message",
  byteCount: (count: number, limit: number) => `${count} / ${limit} bytes`,
  draftTooLarge: "Message must be no more than 16384 UTF-8 bytes.",
  send: "Send",
  sending: "Sending",
  sendFailed: (code: string) => {
    const platformVaultError = platformVaultErrorMessage(code);
    if (platformVaultError !== null) return platformVaultError;
    switch (code) {
      case "packet_payload_too_large":
        return "Message is too large.";
      case "packet_network_unavailable":
        return "Message could not be queued on this device.";
      case "packet_delivery_failed":
        return "Message send failed. Your draft is still here.";
      default:
        return `Message send failed. Your draft is still here. Diagnostic code: ${code}`;
    }
  },
  deliveryState: (
    state: "pending" | "queued" | "verified" | "failed" | "degraded",
  ) => {
    switch (state) {
      case "pending":
        return "Waiting for a verified receipt";
      case "queued":
        return "Submitted to mailbox · Queued";
      case "verified":
        return "Receipt verified";
      case "failed":
        return "Delivery needs attention";
      case "degraded":
        return "Delivery state could not be fully refreshed";
    }
  },
  deliveryRefreshFailed:
    "Delivery activity could not be refreshed. Unproven messages remain neutral.",
  deliveryRefreshing: "Refreshing delivery facts",
  retryDelivery: "Retry delivery",
  retryPending: "Requesting retry",
  retryFailed: (code: string) => `Retry failed. Diagnostic code: ${code}`,
  profileEyebrow: "Conversation profile",
  profileUnavailable: "Profile unavailable",
  profileDisplayName: "Display name",
  profileAbout: "About",
  profileStatusNotPresence: "Status (not presence)",
  profileAccountId: "Account ID",
  profileRelationship: "Relationship",
  profileNotProvided: "Not provided",
  localControls: "Local controls",
  localControlsDetail:
    "Conversation history and read state are stored separately on each device.",
  clearThisDevice: "Clear history on this device",
  clearThisDeviceTitle: "Clear history on this device?",
  clearThisDeviceDetail:
    "This removes this conversation history and read state from this device only.",
  clearThisDeviceBoundary:
    "It does not remove the other person's copy or history stored on another device.",
  confirmClearThisDevice: "Clear this device",
  blockPerson: "Block person",
  controlFailed: (code: string) =>
    platformVaultErrorMessage(code) ??
    `Conversation action failed. Diagnostic code: ${code}`,

  // The DM timeline's Space-invitation card (MVP plan section 2.4): a
  // message whose trimmed text is exactly one recognized Space link renders
  // as this compact card instead of the raw link text. The Join button
  // itself reuses `scopedSpaces.join`.
  spaceInviteCardTitle: "Space invitation",
  spaceInviteCardKind: (kind: "invite" | "join") =>
    kind === "invite" ? "Personal invite link" : "Space join link",
} as const;
