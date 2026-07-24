import type { PersistedEntityRef } from "../../shared/entities/EntityRef";

export const UI_LAYOUT_SCHEMA_VERSION = 1;
export const UI_LAYOUT_MAX_BYTES = 128 * 1024;
export const UI_LAYOUT_MAX_ENTITIES = 512;
export const UI_LAYOUT_MAX_FOLDERS = 64;

const MAX_ID_LENGTH = 256;
const MAX_FOLDER_LABEL_LENGTH = 64;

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

export interface UiLayoutDocument {
  schemaVersion: typeof UI_LAYOUT_SCHEMA_VERSION;
  accountId: string;
  layoutRevision: number;
  dock: DockLayout;
}

export function createDefaultUiLayout(accountId: string): UiLayoutDocument {
  return {
    schemaVersion: UI_LAYOUT_SCHEMA_VERSION,
    accountId,
    layoutRevision: 0,
    dock: {
      pinned: [],
      order: [],
      folders: {},
      preferences: {
        placement: "left",
        density: "comfortable",
      },
    },
  };
}

export function parseUiLayoutDocument(
  input: unknown,
  expectedAccountId: string,
): UiLayoutDocument | null {
  if (!isRecord(input)) return null;
  if (input.schemaVersion !== UI_LAYOUT_SCHEMA_VERSION) return null;
  if (input.accountId !== expectedAccountId || !isBoundedId(input.accountId)) {
    return null;
  }
  if (
    typeof input.layoutRevision !== "number" ||
    !Number.isSafeInteger(input.layoutRevision) ||
    input.layoutRevision < 0
  ) {
    return null;
  }
  const dock = parseDockLayout(input.dock);
  if (dock === null) return null;
  return {
    schemaVersion: UI_LAYOUT_SCHEMA_VERSION,
    accountId: input.accountId,
    layoutRevision: input.layoutRevision,
    dock,
  };
}

function parseDockLayout(input: unknown): DockLayout | null {
  if (!isRecord(input)) return null;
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
  if (!Array.isArray(input) || input.length > UI_LAYOUT_MAX_ENTITIES) {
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
  if (!Array.isArray(input) || input.length > UI_LAYOUT_MAX_ENTITIES) {
    return null;
  }
  const result: DockOrderRef[] = [];
  for (const item of input) {
    if (isRecord(item) && item.kind === "folder") {
      if (!isBoundedId(item.folderId)) return null;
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
    if (!isBoundedId(folderId) || !isRecord(value)) return null;
    if (
      typeof value.label !== "string" ||
      value.label.length === 0 ||
      value.label.length > MAX_FOLDER_LABEL_LENGTH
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
  if (!isRecord(input) || input.placement !== "left") return null;
  if (input.density !== "comfortable" && input.density !== "compact") {
    return null;
  }
  return {
    placement: "left",
    density: input.density,
  };
}

function parseEntityRef(input: unknown): PersistedEntityRef | null {
  if (!isRecord(input)) return null;
  if (input.kind === "contact" && isBoundedId(input.accountId)) {
    return { kind: "contact", accountId: input.accountId };
  }
  if (
    input.kind === "device" &&
    isBoundedId(input.deviceId) &&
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

function isRecord(input: unknown): input is Record<string, unknown> {
  return typeof input === "object" && input !== null && !Array.isArray(input);
}

function isBoundedId(input: unknown): input is string {
  return (
    typeof input === "string" &&
    input.length > 0 &&
    input.length <= MAX_ID_LENGTH
  );
}
