import type { PersistedEntityRef } from "../../shared/entities/EntityRef";
import {
  countGraphemes,
  encodedByteLength,
  UI_LAYOUT_MAX_BYTES,
  UI_LAYOUT_MAX_ENTITY_REFS,
  UI_LAYOUT_MAX_FOLDER_LABEL_BYTES,
  UI_LAYOUT_MAX_FOLDER_LABEL_GRAPHEMES,
  UI_LAYOUT_MAX_FOLDERS,
  UI_LAYOUT_MAX_ID_BYTES,
  UI_LAYOUT_PREVIOUS_SCHEMA_VERSION,
  UI_LAYOUT_SCHEMA_VERSION,
} from "./limits";
import {
  createDefaultMessagesLayout,
  parseMessagesLayout,
  parseMessagesLayoutV3,
  type MessagesLayout,
} from "./messagesSchema";
import {
  createDefaultSpacesLayout,
  parseSpacesLayout,
  type SpacesLayout,
} from "./spacesSchema";

export {
  UI_LAYOUT_MAX_BYTES,
  UI_LAYOUT_MAX_ENTITY_REFS as UI_LAYOUT_MAX_ENTITIES,
  UI_LAYOUT_MAX_FOLDERS,
  UI_LAYOUT_SCHEMA_VERSION,
} from "./limits";
export type {
  AppearanceBackground,
  AppearanceConfig,
  AppearanceOverrides,
  CanvasLayoutNode,
  CanvasPanelInstance,
  CanvasRecord,
  SpaceChannelPanel,
  MessagesDestination,
  MessagesLayout,
} from "./messagesSchema";
export type {
  SpaceChannelPreference,
  SpacesLayout,
} from "./spacesSchema";

export interface DockFolderRef {
  kind: "folder";
  folderId: string;
}

export type DockOrderRef = PersistedEntityRef | DockFolderRef;

export interface DockFolder {
  label: string;
  children: PersistedEntityRef[];
}

export interface DockLayout {
  pinned: PersistedEntityRef[];
  order: DockOrderRef[];
  folders: Record<string, DockFolder>;
  preferences: {
    placement: "left";
    density: "comfortable" | "compact";
  };
}

export interface UiLayoutDocumentV1 {
  schemaVersion: 1;
  accountId: string;
  layoutRevision: number;
  dock: DockLayout;
}

export interface UiLayoutDocumentV2 {
  schemaVersion: 2;
  accountId: string;
  layoutRevision: number;
  dock: DockLayout;
  messages: MessagesLayout;
}

export interface UiLayoutDocumentV3 {
  schemaVersion: 3;
  accountId: string;
  layoutRevision: number;
  dock: DockLayout;
  messages: MessagesLayout;
  spaces: SpacesLayout;
}

export interface UiLayoutDocument {
  schemaVersion: typeof UI_LAYOUT_SCHEMA_VERSION;
  accountId: string;
  layoutRevision: number;
  dock: DockLayout;
  messages: MessagesLayout;
  spaces: SpacesLayout;
}

export function createDefaultUiLayout(accountId: string): UiLayoutDocument {
  return {
    schemaVersion: UI_LAYOUT_SCHEMA_VERSION,
    accountId,
    layoutRevision: 0,
    dock: createDefaultDockLayout(),
    messages: createDefaultMessagesLayout(),
    spaces: createDefaultSpacesLayout(),
  };
}

export function parseUiLayoutDocument(
  input: unknown,
  expectedAccountId: string,
): UiLayoutDocument | null {
  if (
    !hasOnlyKeys(input, [
      "schemaVersion",
      "accountId",
      "layoutRevision",
      "dock",
      "messages",
      "spaces",
    ]) ||
    input.schemaVersion !== UI_LAYOUT_SCHEMA_VERSION ||
    encodedJsonByteLength(input) > UI_LAYOUT_MAX_BYTES ||
    input.accountId !== expectedAccountId ||
    !isBoundedStableId(input.accountId) ||
    !isLayoutRevision(input.layoutRevision)
  ) {
    return null;
  }
  const dock = parseDockLayout(input.dock);
  const messages = parseMessagesLayout(input.messages, isBoundedStableId);
  const spaces = parseSpacesLayout(input.spaces, isBoundedStableId);
  if (dock === null || messages === null || spaces === null) return null;
  return {
    schemaVersion: UI_LAYOUT_SCHEMA_VERSION,
    accountId: input.accountId,
    layoutRevision: input.layoutRevision,
    dock,
    messages,
    spaces,
  };
}

export function parseUiLayoutDocumentV2(
  input: unknown,
  expectedAccountId: string,
): UiLayoutDocumentV2 | null {
  if (
    !hasOnlyKeys(input, [
      "schemaVersion",
      "accountId",
      "layoutRevision",
      "dock",
      "messages",
    ]) ||
    input.schemaVersion !== 2 ||
    encodedJsonByteLength(input) > UI_LAYOUT_MAX_BYTES ||
    input.accountId !== expectedAccountId ||
    !isBoundedStableId(input.accountId) ||
    !isLayoutRevision(input.layoutRevision)
  ) {
    return null;
  }
  const dock = parseDockLayout(input.dock);
  const messages = parseMessagesLayoutV3(input.messages, isBoundedStableId);
  if (dock === null || messages === null) return null;
  return {
    schemaVersion: 2,
    accountId: input.accountId,
    layoutRevision: input.layoutRevision,
    dock,
    messages,
  };
}

export function parseUiLayoutDocumentV3(
  input: unknown,
  expectedAccountId: string,
): UiLayoutDocumentV3 | null {
  if (
    !hasOnlyKeys(input, [
      "schemaVersion",
      "accountId",
      "layoutRevision",
      "dock",
      "messages",
      "spaces",
    ]) ||
    input.schemaVersion !== 3 ||
    encodedJsonByteLength(input) > UI_LAYOUT_MAX_BYTES ||
    input.accountId !== expectedAccountId ||
    !isBoundedStableId(input.accountId) ||
    !isLayoutRevision(input.layoutRevision)
  ) {
    return null;
  }
  const dock = parseDockLayout(input.dock);
  const messages = parseMessagesLayoutV3(input.messages, isBoundedStableId);
  const spaces = parseSpacesLayout(input.spaces, isBoundedStableId);
  if (dock === null || messages === null || spaces === null) return null;
  return {
    schemaVersion: 3,
    accountId: input.accountId,
    layoutRevision: input.layoutRevision,
    dock,
    messages,
    spaces,
  };
}

export function parseUiLayoutDocumentV1(
  input: unknown,
  expectedAccountId: string,
): UiLayoutDocumentV1 | null {
  if (
    !hasOnlyKeys(input, [
      "schemaVersion",
      "accountId",
      "layoutRevision",
      "dock",
    ]) ||
    input.schemaVersion !== 1 ||
    encodedJsonByteLength(input) > UI_LAYOUT_MAX_BYTES ||
    input.accountId !== expectedAccountId ||
    !isBoundedStableId(input.accountId) ||
    !isLayoutRevision(input.layoutRevision)
  ) {
    return null;
  }
  const dock = parseDockLayout(input.dock);
  return dock === null
    ? null
    : {
        schemaVersion: 1,
        accountId: input.accountId,
        layoutRevision: input.layoutRevision,
        dock,
      };
}

function createDefaultDockLayout(): DockLayout {
  return {
    pinned: [],
    order: [],
    folders: {},
    preferences: {
      placement: "left",
      density: "comfortable",
    },
  };
}

function parseDockLayout(input: unknown): DockLayout | null {
  if (!hasOnlyKeys(input, ["pinned", "order", "folders", "preferences"])) {
    return null;
  }
  const pinned = parseEntityArray(input.pinned);
  const order = parseOrderArray(input.order);
  const folders = parseFolders(input.folders);
  const preferences = parsePreferences(input.preferences);
  if (
    pinned === null ||
    order === null ||
    folders === null ||
    preferences === null
  ) {
    return null;
  }
  return { pinned, order, folders, preferences };
}

function parseEntityArray(input: unknown): PersistedEntityRef[] | null {
  if (!Array.isArray(input) || input.length > UI_LAYOUT_MAX_ENTITY_REFS) {
    return null;
  }
  const result: PersistedEntityRef[] = [];
  for (const item of input) {
    const parsed = parseEntityRef(item);
    if (parsed === null) return null;
    result.push(parsed);
  }
  return result;
}

function parseOrderArray(input: unknown): DockOrderRef[] | null {
  if (!Array.isArray(input) || input.length > UI_LAYOUT_MAX_ENTITY_REFS) {
    return null;
  }
  const result: DockOrderRef[] = [];
  for (const item of input) {
    if (hasOnlyKeys(item, ["kind", "folderId"]) && item.kind === "folder") {
      if (!isBoundedStableId(item.folderId)) return null;
      result.push({ kind: "folder", folderId: item.folderId });
      continue;
    }
    const parsed = parseEntityRef(item);
    if (parsed === null) return null;
    result.push(parsed);
  }
  return result;
}

function parseFolders(input: unknown): Record<string, DockFolder> | null {
  if (!isRecord(input)) return null;
  const entries = Object.entries(input);
  if (entries.length > UI_LAYOUT_MAX_FOLDERS) return null;
  const folders: Record<string, DockFolder> = {};
  for (const [folderId, value] of entries) {
    if (
      !isBoundedStableId(folderId) ||
      !hasOnlyKeys(value, ["label", "children"]) ||
      !isBoundedFolderLabel(value.label)
    ) {
      return null;
    }
    const children = parseEntityArray(value.children);
    if (children === null) return null;
    folders[folderId] = { label: value.label, children };
  }
  return folders;
}

function parsePreferences(
  input: unknown,
): DockLayout["preferences"] | null {
  if (
    !hasOnlyKeys(input, ["placement", "density"]) ||
    input.placement !== "left" ||
    (input.density !== "comfortable" && input.density !== "compact")
  ) {
    return null;
  }
  return {
    placement: "left",
    density: input.density,
  };
}

function parseEntityRef(input: unknown): PersistedEntityRef | null {
  if (
    hasOnlyKeys(input, ["kind", "accountId"]) &&
    input.kind === "contact" &&
    isBoundedStableId(input.accountId)
  ) {
    return { kind: "contact", accountId: input.accountId };
  }
  if (
    hasOnlyKeys(input, ["kind", "spaceId"]) &&
    input.kind === "space" &&
    isBoundedStableId(input.spaceId)
  ) {
    return { kind: "space", spaceId: input.spaceId };
  }
  if (
    hasOnlyKeys(input, ["kind", "deviceId", "deviceGeneration"]) &&
    input.kind === "device" &&
    isBoundedStableId(input.deviceId) &&
    typeof input.deviceGeneration === "number" &&
    Number.isSafeInteger(input.deviceGeneration) &&
    input.deviceGeneration >= 0
  ) {
    return {
      kind: "device",
      deviceId: input.deviceId,
      deviceGeneration: input.deviceGeneration,
    };
  }
  return null;
}

export function isBoundedStableId(input: unknown): input is string {
  return (
    typeof input === "string" &&
    input.length > 0 &&
    encodedByteLength(input) <= UI_LAYOUT_MAX_ID_BYTES &&
    !/[\u0000-\u001f\u007f/\\]/u.test(input)
  );
}

function isBoundedFolderLabel(input: unknown): input is string {
  return (
    typeof input === "string" &&
    input.trim().length > 0 &&
    countGraphemes(input) <= UI_LAYOUT_MAX_FOLDER_LABEL_GRAPHEMES &&
    encodedByteLength(input) <= UI_LAYOUT_MAX_FOLDER_LABEL_BYTES &&
    !/[\u0000-\u001f\u007f]/u.test(input)
  );
}

function isLayoutRevision(input: unknown): input is number {
  return (
    typeof input === "number" &&
    Number.isSafeInteger(input) &&
    input >= 0
  );
}

function encodedJsonByteLength(input: unknown): number {
  try {
    return encodedByteLength(JSON.stringify(input));
  } catch {
    return Number.POSITIVE_INFINITY;
  }
}

function hasOnlyKeys<const Key extends string>(
  input: unknown,
  keys: readonly Key[],
): input is Record<Key, unknown> {
  return (
    isRecord(input) &&
    Object.keys(input).every((key) => (keys as readonly string[]).includes(key))
  );
}

function isRecord(input: unknown): input is Record<string, unknown> {
  return typeof input === "object" && input !== null && !Array.isArray(input);
}
