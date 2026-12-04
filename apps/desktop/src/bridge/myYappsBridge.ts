// My Yapps (`src-tauri/src/my_yapps/mod.rs`): the official Yapps shipped inside the app, the ones
// this account added (from the catalog, an add link or a file), and their bundles for the
// commands that send a Yapp into a chat. Ids are the bundle's BLAKE3, lowercase hex.

import { invoke } from "@tauri-apps/api/core";

import { BridgeValidationError } from "./commandErrors";
import { array, assertSafeCount, exactKeys, record } from "./scopedValidation";

const BUNDLE_ID = /^[0-9a-f]{64}$/u;

export interface OfficialYapp {
  id: string;
  name: string;
  description: string | null;
  fileName: string;
  size: number;
}

export type MyYappSource =
  | { kind: "catalog"; appId: string }
  | { kind: "link"; src: string }
  | { kind: "file" };

export interface MyYapp {
  id: string;
  name: string;
  description: string | null;
  fileName: string;
  size: number;
  version: string | null;
  source: MyYappSource;
  addedAtMs: number;
}

export interface MyYappsList {
  official: OfficialYapp[];
  yapps: MyYapp[];
}

export interface MyYappLinkPreview {
  src: string;
  id: string;
  name: string;
  description: string | null;
  author: string | null;
  version: string | null;
  size: number;
  /** The link named an update document, whose size and SHA-256 the host checked. */
  verified: boolean;
}

function text(value: unknown, field: string): string {
  if (typeof value !== "string" || value.length === 0 || value.length > 4_096) {
    throw new BridgeValidationError(`${field} is invalid`);
  }
  return value;
}

function optionalText(value: unknown, field: string): string | null {
  return value === null ? null : text(value, field);
}

function bundleId(value: unknown, field: string): string {
  if (typeof value !== "string" || !BUNDLE_ID.test(value)) throw new BridgeValidationError(`${field} is invalid`);
  return value;
}

function count(value: unknown, field: string): number {
  assertSafeCount(value, field);
  return value as number;
}

function parseSource(value: unknown): MyYappSource {
  const dto = record(value, "My Yapp source");
  switch (dto.kind) {
    case "catalog":
      exactKeys(dto, ["kind", "appId"], "My Yapp source");
      return { kind: "catalog", appId: text(dto.appId, "My Yapp catalog id") };
    case "link":
      exactKeys(dto, ["kind", "src"], "My Yapp source");
      return { kind: "link", src: text(dto.src, "My Yapp link") };
    case "file":
      exactKeys(dto, ["kind"], "My Yapp source");
      return { kind: "file" };
    default:
      throw new BridgeValidationError("My Yapp source is invalid");
  }
}

function parseOfficial(value: unknown): OfficialYapp {
  const dto = record(value, "Official Yapp");
  exactKeys(dto, ["id", "name", "description", "fileName", "size"], "Official Yapp");
  return {
    id: bundleId(dto.id, "Official Yapp id"),
    name: text(dto.name, "Official Yapp name"),
    description: optionalText(dto.description, "Official Yapp description"),
    fileName: text(dto.fileName, "Official Yapp file"),
    size: count(dto.size, "Official Yapp size"),
  };
}

export function parseMyYapp(value: unknown): MyYapp {
  const dto = record(value, "My Yapp");
  exactKeys(dto, ["id", "name", "description", "fileName", "size", "version", "source", "addedAtMs"], "My Yapp");
  return {
    id: bundleId(dto.id, "My Yapp id"),
    name: text(dto.name, "My Yapp name"),
    description: optionalText(dto.description, "My Yapp description"),
    fileName: text(dto.fileName, "My Yapp file"),
    size: count(dto.size, "My Yapp size"),
    version: optionalText(dto.version, "My Yapp version"),
    source: parseSource(dto.source),
    addedAtMs: count(dto.addedAtMs, "My Yapp time"),
  };
}

export function parseMyYappsList(value: unknown): MyYappsList {
  const dto = record(value, "My Yapps");
  exactKeys(dto, ["official", "yapps"], "My Yapps");
  return {
    official: array(dto.official, "Official Yapps").map(parseOfficial),
    yapps: array(dto.yapps, "My Yapps list").map(parseMyYapp),
  };
}

export function parseMyYappLinkPreview(value: unknown): MyYappLinkPreview {
  const dto = record(value, "Yapp link");
  exactKeys(dto, ["src", "id", "name", "description", "author", "version", "size", "verified"], "Yapp link");
  if (typeof dto.verified !== "boolean") throw new BridgeValidationError("Yapp link check is invalid");
  return {
    src: text(dto.src, "Yapp link source"),
    id: bundleId(dto.id, "Yapp link id"),
    name: text(dto.name, "Yapp link name"),
    description: optionalText(dto.description, "Yapp link description"),
    author: optionalText(dto.author, "Yapp link author"),
    version: optionalText(dto.version, "Yapp link version"),
    size: count(dto.size, "Yapp link size"),
    verified: dto.verified,
  };
}

export async function myYappsList(): Promise<MyYappsList> {
  return parseMyYappsList(await invoke<unknown>("my_yapps_list"));
}

export async function myYappsAddFile(fileName: string, bundle: Uint8Array): Promise<MyYapp> {
  return parseMyYapp(await invoke<unknown>("my_yapps_add_file", { request: { fileName, bundle: Array.from(bundle) } }));
}

/**
 * "Save to My Yapps" on a Yapp message: the host keeps a copy of the instance's app from this
 * device's store (never its state), as its catalog entry when `catalogAppId` is the signed entry
 * of exactly these bytes, else as a file. An app already kept answers its entry.
 */
export async function myYappsSaveInstance(instance: string, catalogAppId: string | null): Promise<MyYapp> {
  return parseMyYapp(await invoke<unknown>("my_yapps_save_instance", {
    request: catalogAppId === null ? { instance } : { instance, catalogAppId },
  }));
}

export async function myYappsAddCatalog(appId: string): Promise<MyYapp> {
  return parseMyYapp(await invoke<unknown>("my_yapps_add_catalog", { request: { appId } }));
}

export async function myYappsLinkPreview(src: string, acknowledgeIp: boolean): Promise<MyYappLinkPreview> {
  return parseMyYappLinkPreview(await invoke<unknown>("my_yapps_link_preview", { request: { src, acknowledgeIp } }));
}

export async function myYappsLinkAdd(src: string): Promise<MyYapp> {
  return parseMyYapp(await invoke<unknown>("my_yapps_link_add", { request: { src } }));
}

export async function myYappsUpdate(id: string, acknowledgeIp: boolean): Promise<{ updated: boolean; yapp: MyYapp }> {
  const dto = record(await invoke<unknown>("my_yapps_update", { request: { id, acknowledgeIp } }), "Yapp update");
  exactKeys(dto, ["updated", "yapp"], "Yapp update");
  if (typeof dto.updated !== "boolean") throw new BridgeValidationError("Yapp update is invalid");
  return { updated: dto.updated, yapp: parseMyYapp(dto.yapp) };
}

export async function myYappsRemove(id: string): Promise<boolean> {
  return (await invoke<unknown>("my_yapps_remove", { request: { id } })) === true;
}

export async function myYappsBundle(id: string): Promise<{ fileName: string; bytes: Uint8Array }> {
  const dto = record(await invoke<unknown>("my_yapps_bundle", { request: { id } }), "Yapp bundle");
  exactKeys(dto, ["fileName", "bytes"], "Yapp bundle");
  const bytes = array(dto.bytes, "Yapp bundle bytes");
  if (!bytes.every((byte) => typeof byte === "number" && Number.isInteger(byte) && byte >= 0 && byte <= 255)) {
    throw new BridgeValidationError("Yapp bundle bytes are invalid");
  }
  return { fileName: text(dto.fileName, "Yapp bundle file"), bytes: Uint8Array.from(bytes as number[]) };
}
