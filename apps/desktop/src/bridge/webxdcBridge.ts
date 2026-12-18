// Mini apps (note 33, S4): the instance list a conversation shows as cards, the native runner the
// pane drives, and the signed catalog "Add app" reads. Mirrors `src-tauri/src/webxdc/mod.rs` and
// `src-tauri/src/webxdc_catalog/mod.rs`. Every id here is an opaque host handle: the renderer never
// names a URL, a path or another account's chat; the host resolves the instance from its own store.

import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

import { parseSpaceAttachmentSelection, type SpaceAttachmentSelection } from "./backend";
import { invokeBinary } from "./binaryBridge";
import { BridgeValidationError } from "./commandErrors";
import { array, assertBoolean, assertSafeCount, assertScopedId, exactKeys, record } from "./scopedValidation";
import type { Locale } from "../i18n/locale";
import type { YappSetupValues } from "./yappSetupBridge";

const HEX_ID = /^[0-9a-f]{32}(?:[0-9a-f]{32})?$/u;
const SHA256 = /^[0-9a-f]{64}$/u;

/** One mini app instance this device holds (`WebxdcInstanceDto`). */
export interface WebxdcInstance {
  instance: string;
  peerAccountId: string;
  createdBy: string;
  context: "dm" | "group" | "room";
  manifestName: string;
  iconHash: string | null;
  /** BLAKE3 of the plaintext `.xdc` bytes: the trust key every chat shares. */
  bundleHash: string;
  deliveryId: string;
  bundleContentId: string;
  bundleFileName: string;
  bundleBytes: number;
  lastSerial: number;
  lastSeenSerial: number;
  /** The newest update's summary line, plain text; null when it set none. */
  summary: string | null;
  /** Forward behaviour: a newer Yappers wrote this Yapp; it shows Update and never opens here. */
  needsNewer: boolean;
}

/**
 * Webxdc S5: one group or Space text channel message's mini app (`WebxdcChannelInstanceDto`). The
 * fields a card, the pane and App info read are the DM instance's; where it lives is the channel
 * message `operationId`, and its bundle is that message's file `bundleOriginId`.
 */
export interface WebxdcChannelInstance {
  instance: string;
  roomId: string;
  channelId: string;
  operationId: string;
  createdBy: string;
  /** "group" for a text channel's app (the host's DTO); "room" for an app room's (built by the UI, S6). */
  context: "group" | "room";
  manifestName: string;
  iconHash: string | null;
  /** BLAKE3 of the plaintext `.xdc` bytes: the trust key every chat shares. */
  bundleHash: string;
  bundleOriginId: string;
  bundleFileName: string;
  bundleBytes: number;
  lastSerial: number;
  lastSeenSerial: number;
  summary: string | null;
  /** Forward behaviour: a newer Yappers wrote this Yapp; it shows Update and never opens here. */
  needsNewer: boolean;
}

/** A DM's or a channel's instance: what the card, the pane and App info show. */
export type WebxdcAnyInstance = WebxdcInstance | WebxdcChannelInstance;

/** One `[yappers.l10n.<lang>]` entry; either field may be absent and falls back to the base text. */
export interface WebxdcManifestLocalized {
  name: string | null;
  description: string | null;
}

/** What a Yapp says about itself in `[yappers]` (`ManifestMetadata` in the host). */
export interface WebxdcManifest {
  description: string | null;
  author: string | null;
  /** An `https` address the host checked whole; shown as text, never opened by the card. */
  homepage: string | null;
  categories: string[];
  l10n: Readonly<Record<string, WebxdcManifestLocalized>>;
  /** `[yappers] storage_quota` in compressed bytes; null when undeclared. */
  storageQuotaBytes: number | null;
  /** The `[yappers] permissions` this build knows; an unknown one is dropped and shown nowhere. */
  permissions: YappPermission[];
  linkVideo: boolean;
}

/** A permission a Yapp may ask for (`YappPermission` in the host); the set only grows. */
export type YappPermission = "notifications";
const YAPP_PERMISSIONS: ReadonlySet<string> = new Set<YappPermission>(["notifications"]);

const MANIFEST_KEYS = [
  "description", "author", "homepage", "categories", "l10n", "storageQuotaBytes", "permissions", "linkVideo",
] as const;
const LOCALIZED_KEYS = ["name", "description"] as const;
const MANIFEST_CATEGORIES = new Set(["games", "productivity", "social", "tools", "fun"]);

function optionalText(value: unknown, field: string): string | null {
  if (value === null) return null;
  assertText(value, field);
  return value;
}

/** A homepage is shown only as an `https` address; anything else is dropped. */
function httpsText(value: string | null): string | null {
  if (value === null) return null;
  try {
    return new URL(value).protocol === "https:" ? value : null;
  } catch {
    return null;
  }
}

export function parseWebxdcManifest(value: unknown): WebxdcManifest {
  const dto = record(value, "Yapp manifest");
  exactKeys(dto, MANIFEST_KEYS, "Yapp manifest");
  assertBoolean(dto.linkVideo, "Yapp link video");
  const categories = array(dto.categories, "Yapp manifest categories");
  if (categories.length > 5 || !categories.every((category) => typeof category === "string" && MANIFEST_CATEGORIES.has(category))) {
    throw new BridgeValidationError("Yapp manifest categories are invalid");
  }
  const l10n = record(dto.l10n, "Yapp manifest l10n");
  const localized: Record<string, WebxdcManifestLocalized> = Object.create(null);
  for (const [language, entry] of Object.entries(l10n)) {
    if (!/^[A-Za-z][A-Za-z0-9-]{1,34}$/u.test(language)) {
      throw new BridgeValidationError("Yapp manifest language is invalid");
    }
    const text = record(entry, "Yapp manifest localized text");
    exactKeys(text, LOCALIZED_KEYS, "Yapp manifest localized text");
    localized[language] = {
      name: optionalText(text.name, "Yapp manifest localized name"),
      description: optionalText(text.description, "Yapp manifest localized description"),
    };
  }
  return {
    description: optionalText(dto.description, "Yapp manifest description"),
    author: optionalText(dto.author, "Yapp manifest author"),
    homepage: httpsText(optionalText(dto.homepage, "Yapp manifest homepage")),
    categories: categories as string[],
    l10n: localized,
    storageQuotaBytes: quotaBytes(dto.storageQuotaBytes),
    linkVideo: dto.linkVideo,
    permissions: [...new Set(array(dto.permissions, "Yapp manifest permissions")
      .filter((id): id is YappPermission => typeof id === "string" && YAPP_PERMISSIONS.has(id)))],
  };
}

function quotaBytes(value: unknown): number | null {
  if (value === null) return null;
  if (typeof value !== "number" || !Number.isInteger(value) || value <= 0 || value > 33_554_432) {
    throw new BridgeValidationError("Yapp manifest storage quota is invalid");
  }
  return value;
}

/**
 * One permission of one Yapp on this device (`PermissionState` in the host): `prompt` was never
 * answered, `off` means the Settings switch "Yapps can send notifications" is off.
 */
export type YappPermissionState = "granted" | "denied" | "prompt" | "off";
const PERMISSION_STATES: ReadonlySet<string> = new Set<YappPermissionState>(["granted", "denied", "prompt", "off"]);

export interface YappPermissions {
  notifications: YappPermissionState;
}

export function parseYappPermissions(value: unknown): YappPermissions {
  const dto = record(value, "Yapp permissions");
  exactKeys(dto, ["notifications"], "Yapp permissions");
  if (typeof dto.notifications !== "string" || !PERMISSION_STATES.has(dto.notifications)) {
    throw new BridgeValidationError("Yapp permission state is invalid");
  }
  return { notifications: dto.notifications as YappPermissionState };
}

/** The permissions this device keeps for the Yapp with `bundleHash` (through its identity). */
export async function webxdcPermissions(bundleHash: string): Promise<YappPermissions> {
  if (!SHA256.test(bundleHash)) throw new BridgeValidationError("Yapp bundle hash is invalid");
  return parseYappPermissions(await invoke<unknown>("webxdc_permissions", { request: { bundleHash } }));
}

/** The person's answer at the open gate, or App info's switch; a no deletes the Yapp's reminders. */
export async function answerWebxdcPermission(
  bundleHash: string,
  permission: YappPermission,
  allow: boolean,
): Promise<YappPermissions> {
  if (!SHA256.test(bundleHash)) throw new BridgeValidationError("Yapp bundle hash is invalid");
  return parseYappPermissions(await invoke<unknown>("webxdc_permission_answer", {
    request: { bundleHash, permission, allow },
  }));
}

function parseNotificationsSetting(value: unknown): boolean {
  const dto = record(value, "Yapp notifications setting");
  exactKeys(dto, ["enabled"], "Yapp notifications setting");
  assertBoolean(dto.enabled, "Yapp notifications setting");
  return dto.enabled;
}

/** The window handled one `yapp-reminders-due` event: its reminders (`[instance, id]`) go. */
export async function acknowledgeYappReminders(keys: Array<[string, string]>): Promise<void> {
  await invoke<void>("yapp_reminders_ack", { request: { keys } });
}

/** The app's look as a themed Yapp sees it (`webxdc/theme.rs`): `--yp-<name>` values by name. */
export interface YappTheme {
  look: string;
  scheme: "light" | "dark";
  vars: Record<string, string>;
}

/** Hands the current look to the host for Yapps that use the Yappers theme. */
export async function webxdcSetTheme(theme: YappTheme): Promise<void> {
  await invoke<void>("webxdc_set_theme", { request: { theme } });
}

/** Settings: "Yapps can send notifications". */
export async function yappNotificationsEnabled(): Promise<boolean> {
  return parseNotificationsSetting(await invoke<unknown>("yapp_notifications_setting"));
}

export async function setYappNotificationsEnabled(enabled: boolean): Promise<boolean> {
  return parseNotificationsSetting(await invoke<unknown>("yapp_notifications_set_enabled", { request: { enabled } }));
}

/**
 * Webxdc S6: an app room's current pin (`WebxdcAppRoomPinDto`): the app, its version (the bundle
 * hash), who set it when, and -- once the pinned bundle's message is on this device -- the instance
 * the runner opens and the bundle file it fetches. The instance fields are all set or all null.
 */
export interface WebxdcAppRoomPin {
  name: string;
  bundleHash: string;
  bundleBytes: number;
  stateEpoch: number;
  /** Forward behaviour: the pin names a mode this build does not run. */
  needsNewer: boolean;
  pinnedBy: string;
  pinnedAtMs: number;
  instance: string | null;
  bundleOperationId: string | null;
  bundleOriginId: string | null;
  bundleFileName: string | null;
  bundleMediaType: string | null;
  bundleCiphertextBytes: number | null;
}

/** Webxdc S6: what an app room shows (`WebxdcAppRoomDto`). */
export interface WebxdcAppRoom {
  canInstall: boolean;
  pin: WebxdcAppRoomPin | null;
}

const APP_ROOM_PIN_KEYS = [
  "name", "bundleHash", "bundleBytes", "stateEpoch", "needsNewer", "pinnedBy", "pinnedAtMs", "instance",
  "bundleOperationId", "bundleOriginId", "bundleFileName", "bundleMediaType", "bundleCiphertextBytes",
] as const;

export function parseWebxdcAppRoom(value: unknown): WebxdcAppRoom {
  const dto = record(value, "App room");
  exactKeys(dto, ["canInstall", "pin"], "App room");
  assertBoolean(dto.canInstall, "App room canInstall");
  if (dto.pin === null) return { canInstall: dto.canInstall, pin: null };
  const pin = record(dto.pin, "App room pin");
  exactKeys(pin, APP_ROOM_PIN_KEYS, "App room pin");
  assertText(pin.name, "App room app name");
  if (typeof pin.bundleHash !== "string" || !SHA256.test(pin.bundleHash)) {
    throw new BridgeValidationError("App room bundle hash is invalid");
  }
  for (const field of ["bundleBytes", "stateEpoch", "pinnedAtMs"] as const) assertSafeCount(pin[field], `App room ${field}`);
  assertBoolean(pin.needsNewer, "App room needsNewer");
  assertScopedId(pin.pinnedBy, "App room pinnedBy");
  const resolved = pin.instance !== null;
  if (resolved) {
    assertHexId(pin.instance, "App room instance");
    assertScopedId(pin.bundleOperationId, "App room bundleOperationId");
    assertScopedId(pin.bundleOriginId, "App room bundleOriginId");
    assertText(pin.bundleFileName, "App room bundleFileName");
    assertText(pin.bundleMediaType, "App room bundleMediaType");
    assertSafeCount(pin.bundleCiphertextBytes, "App room bundleCiphertextBytes");
  } else {
    for (const field of ["bundleOperationId", "bundleOriginId", "bundleFileName", "bundleMediaType", "bundleCiphertextBytes"] as const) {
      if (pin[field] !== null) throw new BridgeValidationError(`App room ${field} is invalid`);
    }
  }
  return { canInstall: dto.canInstall, pin: pin as unknown as WebxdcAppRoomPin };
}

/** What the pane reads of the host's one runner (`WebxdcStatus`, the fields the UI uses). */
export interface WebxdcStatus {
  available: boolean;
  /** A reason the user can fix: `webview_outdated` (Android System WebView too old). */
  reasonCode: string | null;
  /** Why the last open could not start the view, in the engine's words; `null` once one opens. */
  failureDetail: string | null;
  open: boolean;
  visible: boolean;
  instance: string | null;
  manifestName: string | null;
  storageBytes: number;
  storageError: boolean;
}

export interface WebxdcRect {
  x: number;
  y: number;
  width: number;
  height: number;
}

const INSTANCE_KEYS = [
  "instance", "peerAccountId", "createdBy", "context", "manifestName", "iconHash", "bundleHash", "deliveryId",
  "bundleContentId", "bundleFileName", "bundleBytes", "lastSerial",
  "lastSeenSerial", "summary", "needsNewer",
] as const;

function assertHexId(value: unknown, field: string): asserts value is string {
  if (typeof value !== "string" || !HEX_ID.test(value)) throw new BridgeValidationError(`${field} is invalid`);
}

function assertText(value: unknown, field: string): asserts value is string {
  if (typeof value !== "string") throw new BridgeValidationError(`${field} is invalid`);
}

export function parseWebxdcInstance(value: unknown): WebxdcInstance {
  const dto = record(value, "Mini app instance");
  exactKeys(dto, INSTANCE_KEYS, "Mini app instance");
  assertHexId(dto.instance, "Mini app instance id");
  assertScopedId(dto.peerAccountId, "Mini app peer");
  assertScopedId(dto.createdBy, "Mini app creator");
  if (dto.context !== "dm" && dto.context !== "group" && dto.context !== "room") {
    throw new BridgeValidationError("Mini app context is invalid");
  }
  assertText(dto.manifestName, "Mini app name");
  if (dto.iconHash !== null) assertText(dto.iconHash, "Mini app icon hash");
  if (typeof dto.bundleHash !== "string" || !SHA256.test(dto.bundleHash)) {
    throw new BridgeValidationError("Mini app bundle hash is invalid");
  }
  assertHexId(dto.deliveryId, "Mini app message");
  assertHexId(dto.bundleContentId, "Mini app bundle");
  assertText(dto.bundleFileName, "Mini app file name");
  for (const field of ["bundleBytes", "lastSerial", "lastSeenSerial"] as const) {
    assertSafeCount(dto[field], `Mini app ${field}`);
  }
  if (dto.summary !== null) assertText(dto.summary, "Mini app summary");
  assertBoolean(dto.needsNewer, "Mini app needsNewer");
  return dto as unknown as WebxdcInstance;
}

const CHANNEL_INSTANCE_KEYS = [
  "instance", "roomId", "channelId", "operationId", "createdBy", "context", "manifestName", "iconHash",
  "bundleHash", "bundleOriginId", "bundleFileName", "bundleBytes", "lastSerial",
  "lastSeenSerial", "summary", "needsNewer",
] as const;

export function parseWebxdcChannelInstance(value: unknown): WebxdcChannelInstance {
  const dto = record(value, "Mini app channel instance");
  exactKeys(dto, CHANNEL_INSTANCE_KEYS, "Mini app channel instance");
  assertHexId(dto.instance, "Mini app instance id");
  for (const field of ["roomId", "channelId", "operationId", "createdBy", "bundleOriginId"] as const) {
    assertScopedId(dto[field], `Mini app ${field}`);
  }
  if (dto.context !== "group") throw new BridgeValidationError("Mini app context is invalid");
  assertText(dto.manifestName, "Mini app name");
  if (dto.iconHash !== null) assertText(dto.iconHash, "Mini app icon hash");
  if (typeof dto.bundleHash !== "string" || !SHA256.test(dto.bundleHash)) {
    throw new BridgeValidationError("Mini app channel bundle hash is invalid");
  }
  assertText(dto.bundleFileName, "Mini app file name");
  for (const field of ["bundleBytes", "lastSerial", "lastSeenSerial"] as const) {
    assertSafeCount(dto[field], `Mini app ${field}`);
  }
  if (dto.summary !== null) assertText(dto.summary, "Mini app summary");
  assertBoolean(dto.needsNewer, "Mini app needsNewer");
  return dto as unknown as WebxdcChannelInstance;
}

export function parseWebxdcStatus(value: unknown): WebxdcStatus {
  const dto = record(value, "Mini app status");
  assertBoolean(dto.available, "Mini app available");
  if (dto.reasonCode !== null) assertText(dto.reasonCode, "Mini app unavailable reason");
  const failureDetail = dto.failureDetail ?? null;
  if (failureDetail !== null) assertText(failureDetail, "Mini app failure detail");
  assertBoolean(dto.open, "Mini app open");
  assertBoolean(dto.visible, "Mini app visible");
  if (dto.instance !== null) assertHexId(dto.instance, "Mini app status instance");
  if (dto.manifestName !== null) assertText(dto.manifestName, "Mini app status name");
  assertSafeCount(dto.storageBytes, "Mini app storage bytes");
  assertBoolean(dto.storageError, "Mini app storage error");
  return {
    available: dto.available,
    reasonCode: dto.reasonCode as string | null,
    failureDetail: failureDetail as string | null,
    open: dto.open,
    visible: dto.visible,
    instance: dto.instance as string | null,
    manifestName: dto.manifestName as string | null,
    storageBytes: dto.storageBytes,
    storageError: dto.storageError,
  };
}

/** Whether this platform can run mini apps at all (the ship rule's answer). */
export async function webxdcPlatformStatus(): Promise<WebxdcStatus> {
  return parseWebxdcStatus(await invoke<unknown>("webxdc_platform_status"));
}

/** The instances of one conversation, oldest first. */
export async function webxdcInstances(peerAccountId: string): Promise<WebxdcInstance[]> {
  assertScopedId(peerAccountId, "peerAccountId");
  return array(await invoke<unknown>("webxdc_instances", { peerAccountId }), "Mini app instances").map(parseWebxdcInstance);
}

/** The trust card's self-description, read from the exact bundle this device would run. */
export async function webxdcManifest(instance: string, expectedBundleHash: string): Promise<WebxdcManifest> {
  assertHexId(instance, "instance");
  if (!SHA256.test(expectedBundleHash)) throw new BridgeValidationError("Yapp manifest hash is invalid");
  return parseWebxdcManifest(await invoke<unknown>("webxdc_manifest", {
    request: { instance, expectedBundleHash },
  }));
}

/** A Yapp's icon picture as the host read it from the bundle (`WebxdcIconDto`). */
export interface WebxdcIcon {
  mime: string;
  base64: string;
}

/** Which Yapp's icon to read: a held Yapp by bundle hash, or a Yapp message's instance. */
export type WebxdcIconSource = { kind: "held"; id: string } | { kind: "instance"; instance: string };

const ICON_MIME = /^image\/(?:png|jpeg|gif|webp|svg\+xml)$/u;
const BASE64 = /^[A-Za-z0-9+/]*={0,2}$/u;
/** The host refuses icons over 256 KiB; base64 makes that 4/3 as long. */
const MAX_ICON_BASE64 = 350_000;

export function parseWebxdcIcon(value: unknown): WebxdcIcon | null {
  if (value === null) return null;
  const dto = record(value, "Yapp icon");
  exactKeys(dto, ["mime", "base64"], "Yapp icon");
  if (typeof dto.mime !== "string" || !ICON_MIME.test(dto.mime)) throw new BridgeValidationError("Yapp icon type is invalid");
  if (typeof dto.base64 !== "string" || dto.base64.length === 0 || dto.base64.length > MAX_ICON_BASE64 || !BASE64.test(dto.base64)) {
    throw new BridgeValidationError("Yapp icon data is invalid");
  }
  return { mime: dto.mime, base64: dto.base64 };
}

/** A Yapp's own icon from its bundle, or null when it has none (the generic mark stays). */
export async function webxdcIcon(source: WebxdcIconSource): Promise<WebxdcIcon | null> {
  if (source.kind === "held") {
    if (!SHA256.test(source.id)) throw new BridgeValidationError("Yapp icon id is invalid");
  } else {
    assertHexId(source.instance, "instance");
  }
  return parseWebxdcIcon(await invoke<unknown>("webxdc_icon", { request: source }));
}

/** Record the effective storage quota the person accepted for this bundle. */
export async function answerYappStorageQuota(bundleHash: string, bytes: number): Promise<void> {
  if (!SHA256.test(bundleHash)) throw new BridgeValidationError("Yapp bundle hash is invalid");
  assertSafeCount(bytes, "Yapp storage quota");
  await invoke("answer_yapp_storage_quota", { bundleHash, bytes });
}

/** Send one verified `.xdc` into a DM as a new instance. */
export async function webxdcSendInstance(
  peerAccountId: string,
  fileName: string,
  bundle: Uint8Array,
  setup: YappSetupValues | null = null,
): Promise<string> {
  assertScopedId(peerAccountId, "peerAccountId");
  const response = record(
    await invokeBinary<unknown>("webxdc_send_instance", { request: { peerAccountId, fileName, setup } }, bundle),
    "Mini app send",
  );
  assertHexId(response.instance, "Mini app sent instance");
  return response.instance;
}

/**
 * Webxdc S5: the mini app the channel message `operationId` starts, written on this device the
 * first time a card asks; `null` when the message's `.xdc` is a plain file.
 */
export async function webxdcChannelInstance(
  roomId: string,
  channelId: string,
  operationId: string,
): Promise<WebxdcChannelInstance | null> {
  assertScopedId(roomId, "roomId");
  assertScopedId(channelId, "channelId");
  assertScopedId(operationId, "operationId");
  const value = await invoke<unknown>("webxdc_channel_instance", { request: { roomId, channelId, operationId } });
  return value === null ? null : parseWebxdcChannelInstance(value);
}

/** Webxdc S6: an app room's pin and instance; the host writes the instance the first time it sees the pin. */
export async function webxdcAppRoom(roomId: string, channelId: string): Promise<WebxdcAppRoom> {
  assertScopedId(roomId, "roomId");
  assertScopedId(channelId, "channelId");
  return parseWebxdcAppRoom(await invoke<unknown>("webxdc_app_room", { request: { roomId, channelId } }));
}

/**
 * Webxdc S6: set or change an app room's app: the host verifies the bundle, publishes it as a file in
 * the room and pins it. `resetState` starts empty state; answers the pin's operation id.
 */
export async function webxdcSetChannelApp(
  roomId: string,
  channelId: string,
  fileName: string,
  bundle: Uint8Array,
  options: { resetState: boolean },
  setup: YappSetupValues | null = null,
): Promise<string> {
  assertScopedId(roomId, "roomId");
  assertScopedId(channelId, "channelId");
  const operation = await invokeBinary<unknown>("webxdc_set_channel_app", {
    request: { roomId, channelId, fileName, resetState: options.resetState, setup },
  }, bundle);
  assertScopedId(operation, "App room pin operation");
  return operation;
}

/** Webxdc S5: send one verified `.xdc` into a group or Space text channel; answers the message's create. */
export async function webxdcSendChannelInstance(
  roomId: string,
  channelId: string,
  fileName: string,
  bundle: Uint8Array,
  setup: YappSetupValues | null = null,
): Promise<string> {
  assertScopedId(roomId, "roomId");
  assertScopedId(channelId, "channelId");
  const response = record(
    await invokeBinary<unknown>("webxdc_send_channel_instance", {
      request: { roomId, channelId, fileName, setup },
    }, bundle),
    "Mini app channel send",
  );
  exactKeys(response, ["messageId", "operationId"], "Mini app channel send");
  assertScopedId(response.messageId, "Mini app sent message");
  assertScopedId(response.operationId, "Mini app sent operation");
  return response.operationId;
}

/** Open the instance's native view over `rect` (CSS pixels of the main window). */
export async function webxdcOpen(
  instance: string,
  rect: WebxdcRect,
  selfName: string,
  expectedBundleHash: string,
  deployerName = "",
): Promise<WebxdcStatus> {
  assertHexId(instance, "instance");
  if (!SHA256.test(expectedBundleHash)) throw new BridgeValidationError("Mini app expected hash is invalid");
  return parseWebxdcStatus(await invoke<unknown>("webxdc_open", {
    request: { ...rect, instance, selfName, deployerName, expectedBundleHash },
  }));
}

export async function webxdcClose(instance?: string): Promise<WebxdcStatus> {
  return parseWebxdcStatus(await invoke<unknown>("webxdc_close", instance ? { instance } : undefined));
}

/**
 * Reclaim a live mobile view for another runner: the host hands its queued updates to the
 * instance-bound native queue, saves its storage row and closes it. A refused handoff leaves
 * the view open so the reclaim can be retried without losing accepted edits.
 */
export async function webxdcReclaim(instance: string): Promise<WebxdcStatus> {
  assertHexId(instance, "instance");
  return parseWebxdcStatus(await invoke<unknown>("webxdc_reclaim", { instance }));
}

export async function webxdcSetVisible(visible: boolean, instance?: string): Promise<WebxdcStatus> {
  return parseWebxdcStatus(await invoke<unknown>("webxdc_set_visible", { visible, instance }));
}

/** Move the native view to follow the pane's content box. */
export async function webxdcSetBounds(rect: WebxdcRect, instance?: string): Promise<WebxdcStatus> {
  return parseWebxdcStatus(await invoke<unknown>("webxdc_set_bounds", { request: rect, instance }));
}

/** Note 33, S7: the host's event when the open app's realtime channel starts or ends. */
export const WEBXDC_REALTIME_EVENT = "webxdc-realtime";

/**
 * Which instance's realtime channel changed, whether it is live now, and (S7r2) why an app room's
 * live session would not take it: this device is in a call ("busy") or the session is "full".
 */
export interface WebxdcRealtimeChange {
  instance: string;
  live: boolean;
  refused: "busy" | "full" | null;
}

export function parseWebxdcRealtimeChange(value: unknown): WebxdcRealtimeChange {
  const dto = record(value, "Mini app realtime");
  exactKeys(dto, ["instance", "live", "refused"], "Mini app realtime");
  assertHexId(dto.instance, "Mini app realtime instance");
  assertBoolean(dto.live, "Mini app realtime live");
  if (dto.refused !== null && dto.refused !== "busy" && dto.refused !== "full") {
    throw new BridgeValidationError("Mini app realtime refusal is invalid");
  }
  return { instance: dto.instance as string, live: dto.live, refused: dto.refused };
}

/** Hands on every well-formed realtime change; a malformed event is ignored. */
export function listenWebxdcRealtime(onChange: (change: WebxdcRealtimeChange) => void): Promise<UnlistenFn> {
  return listen<unknown>(WEBXDC_REALTIME_EVENT, (event) => {
    let change: WebxdcRealtimeChange;
    try {
      change = parseWebxdcRealtimeChange(event.payload);
    } catch {
      return;
    }
    onChange(change);
  });
}

/** HUNT-apps-2: the host's event when it refused to author an update the open app sent. */
export const WEBXDC_SEND_REFUSED_EVENT = "webxdc-send-refused";

/** Which app's update was refused, and the refusal's command code. */
export interface WebxdcSendRefused {
  instance: string;
  code: string;
}

export function parseWebxdcSendRefused(value: unknown): WebxdcSendRefused {
  const dto = record(value, "Mini app send refusal");
  exactKeys(dto, ["instance", "code"], "Mini app send refusal");
  assertHexId(dto.instance, "Mini app send refusal instance");
  if (typeof dto.code !== "string" || dto.code.length === 0 || dto.code.length > 128) {
    throw new Error("Mini app send refusal code is invalid");
  }
  return { instance: dto.instance as string, code: dto.code };
}

/** Hands on every well-formed send refusal; a malformed event is ignored. */
export function listenWebxdcSendRefused(onRefused: (refused: WebxdcSendRefused) => void): Promise<UnlistenFn> {
  return listen<unknown>(WEBXDC_SEND_REFUSED_EVENT, (event) => {
    let refused: WebxdcSendRefused;
    try {
      refused = parseWebxdcSendRefused(event.payload);
    } catch {
      return;
    }
    onRefused(refused);
  });
}

/** The host closed the open Yapp: it stopped responding (a loop, a crash, its renderer gone). */
export const WEBXDC_UNRESPONSIVE_EVENT = "webxdc-unresponsive";

/**
 * This device's share of the open Yapp changed: `nearly_full` before any update is refused,
 * `full` once only a checkpoint saves, `open` again after a checkpoint freed it.
 */
export const WEBXDC_STORAGE_STATE_EVENT = "webxdc-storage-state";

export type WebxdcStorageState = "open" | "nearly_full" | "full";

export interface WebxdcStorageStateChange {
  instance: string;
  state: WebxdcStorageState;
}

export function parseWebxdcStorageState(value: unknown): WebxdcStorageStateChange {
  const dto = record(value, "Yapp storage state");
  exactKeys(dto, ["instance", "state"], "Yapp storage state");
  assertHexId(dto.instance, "Yapp storage state instance");
  if (dto.state !== "open" && dto.state !== "nearly_full" && dto.state !== "full") {
    throw new Error("Yapp storage state is invalid");
  }
  return { instance: dto.instance as string, state: dto.state };
}

/** Hands on every well-formed storage state change; a malformed one is ignored. */
export function listenWebxdcStorageState(
  onChange: (change: WebxdcStorageStateChange) => void,
): Promise<UnlistenFn> {
  return listen<unknown>(WEBXDC_STORAGE_STATE_EVENT, (event) => {
    let change: WebxdcStorageStateChange;
    try {
      change = parseWebxdcStorageState(event.payload);
    } catch {
      return;
    }
    onChange(change);
  });
}

/** The instance an unresponsive event names. */
export function parseWebxdcInstanceEvent(value: unknown): string {
  const dto = record(value, "Yapp event");
  exactKeys(dto, ["instance"], "Yapp event");
  assertHexId(dto.instance, "Yapp event instance");
  return dto.instance as string;
}

/** Hands on the instance of every well-formed `event`; a malformed one is ignored. */
export function listenWebxdcInstanceEvent(
  event: typeof WEBXDC_UNRESPONSIVE_EVENT,
  onEvent: (instance: string) => void,
): Promise<UnlistenFn> {
  return listen<unknown>(event, (message) => {
    let instance: string;
    try {
      instance = parseWebxdcInstanceEvent(message.payload);
    } catch {
      return;
    }
    onEvent(instance);
  });
}

/** A phone's `importFiles`: the open Yapp asks the person for files from this device. */
export const WEBXDC_IMPORT_REQUEST_EVENT = "webxdc-import-request";

export interface WebxdcImportRequest {
  instance: string;
  id: string;
  /** The system file input's `accept` entries: extensions (".ics") and MIME types. */
  accept: string[];
  multiple: boolean;
  maxFiles: number;
  maxFileBytes: number;
  maxTotalBytes: number;
}

export function parseWebxdcImportRequest(value: unknown): WebxdcImportRequest {
  const dto = record(value, "Yapp import request");
  exactKeys(dto, ["instance", "id", "accept", "multiple", "maxFiles", "maxFileBytes", "maxTotalBytes"], "Yapp import request");
  assertHexId(dto.instance, "Yapp import request instance");
  if (typeof dto.id !== "string" || !/^[A-Za-z0-9_-]{1,64}$/u.test(dto.id)) {
    throw new BridgeValidationError("Yapp import request id is invalid");
  }
  const accept = array(dto.accept, "Yapp import request accept");
  if (accept.length > 64 || !accept.every((entry) => typeof entry === "string"
    && /^(\.[A-Za-z0-9]+|[A-Za-z0-9.+*-]+\/[A-Za-z0-9.+*-]+)$/u.test(entry))) {
    throw new BridgeValidationError("Yapp import request accept is invalid");
  }
  assertBoolean(dto.multiple, "Yapp import request multiple");
  assertSafeCount(dto.maxFiles, "Yapp import request max files");
  assertSafeCount(dto.maxFileBytes, "Yapp import request max file bytes");
  assertSafeCount(dto.maxTotalBytes, "Yapp import request max total bytes");
  return {
    instance: dto.instance as string,
    id: dto.id,
    accept: accept as string[],
    multiple: dto.multiple as boolean,
    maxFiles: dto.maxFiles as number,
    maxFileBytes: dto.maxFileBytes as number,
    maxTotalBytes: dto.maxTotalBytes as number,
  };
}

export function listenWebxdcImportRequest(onRequest: (request: WebxdcImportRequest) => void): Promise<UnlistenFn> {
  return listen<unknown>(WEBXDC_IMPORT_REQUEST_EVENT, (message) => {
    let request: WebxdcImportRequest;
    try {
      request = parseWebxdcImportRequest(message.payload);
    } catch {
      return;
    }
    onRequest(request);
  });
}

/** Answers a phone import request with the picked files (none when the person cancelled). */
export async function webxdcImportAnswer(
  instance: string,
  id: string,
  files: readonly { name: string; data: string }[],
): Promise<void> {
  await invoke<unknown>("webxdc_import_answer", { request: { instance, id, files } });
}

/** Standard webxdc `sendToChat`: the host staged a draft for one conversation. */
export const WEBXDC_DRAFT_EVENT = "webxdc-draft";

export type WebxdcDraftTarget =
  | { kind: "dm"; peerAccountId: string }
  | { kind: "space"; spaceId: string; channelId: string };

export interface WebxdcDraftEvent {
  instance: string;
  target: WebxdcDraftTarget;
  text: string;
  /** The file the app attached, already staged as this conversation's selection. */
  selection: SpaceAttachmentSelection | null;
}

export function webxdcDraftKey(target: WebxdcDraftTarget): string {
  return target.kind === "dm"
    ? `dm:${target.peerAccountId}`
    : `space:${target.spaceId}:${target.channelId}`;
}

export function parseWebxdcDraft(value: unknown): WebxdcDraftEvent {
  const dto = record(value, "Yapp draft");
  exactKeys(dto, ["instance", "target", "text", "selection"], "Yapp draft");
  assertHexId(dto.instance, "Yapp draft instance");
  assertText(dto.text, "Yapp draft text");
  const target = record(dto.target, "Yapp draft target");
  let parsedTarget: WebxdcDraftTarget;
  if (target.kind === "dm") {
    exactKeys(target, ["kind", "peerAccountId"], "Yapp draft target");
    assertScopedId(target.peerAccountId, "Yapp draft peer");
    parsedTarget = { kind: "dm", peerAccountId: target.peerAccountId };
  } else if (target.kind === "space") {
    exactKeys(target, ["kind", "spaceId", "channelId"], "Yapp draft target");
    assertScopedId(target.spaceId, "Yapp draft Space");
    assertScopedId(target.channelId, "Yapp draft channel");
    parsedTarget = {
      kind: "space",
      spaceId: target.spaceId,
      channelId: target.channelId,
    };
  } else {
    throw new BridgeValidationError("Yapp draft target is invalid");
  }
  return {
    instance: dto.instance,
    target: parsedTarget,
    text: dto.text,
    selection: dto.selection === null ? null : parseSpaceAttachmentSelection(dto.selection),
  };
}

/** Hands on every well-formed draft; a malformed event is ignored. */
export function listenWebxdcDraft(onDraft: (draft: WebxdcDraftEvent) => void): Promise<UnlistenFn> {
  return listen<unknown>(WEBXDC_DRAFT_EVENT, (event) => {
    let draft: WebxdcDraftEvent;
    try {
      draft = parseWebxdcDraft(event.payload);
    } catch {
      return;
    }
    onDraft(draft);
  });
}

/** Delete the instance on this device: its updates, its storage and its runner. */
/** Yapps compaction: the open app room Yapp's exported state becomes its next epoch's start. */
export async function webxdcCompactRoom(instance: string): Promise<string> {
  assertHexId(instance, "instance");
  return invoke<string>("webxdc_compact_room", { instance });
}

export async function webxdcRemoveInstance(instance: string): Promise<void> {
  assertHexId(instance, "instance");
  await invoke<unknown>("webxdc_remove_instance", { instance });
}

// ---------------------------------------------------------------------------
// The signed catalog (docs/design/webxdc-catalog.md).

/** A catalog text in every language the signed catalog carries; `en` is required and unknown language keys are kept. */
export type WebxdcCatalogText = Partial<Record<Locale, string>> & Record<string, string> & { en: string };

export interface WebxdcCatalogApp {
  id: string;
  /** `en` is required; the signed catalog may carry any other language key. */
  name: WebxdcCatalogText;
  description: WebxdcCatalogText;
  version: string;
  sha256: string;
  size: number;
  licence: string;
  source: string;
  minApi: number;
  supported: boolean;
}

export interface WebxdcCatalog {
  apps: WebxdcCatalogApp[];
  catalogSha256: string;
  keyFingerprint: string;
}


function localized(value: unknown, field: string): WebxdcCatalogText {
  const dto = record(value, field);
  if (typeof dto.en !== "string") throw new BridgeValidationError(`${field} en is invalid`);
  const text: WebxdcCatalogText = { en: dto.en };
  for (const [language, entry] of Object.entries(dto)) {
    if (typeof entry !== "string") throw new BridgeValidationError(`${field} ${language} is invalid`);
    if (language !== "en") text[language] = entry;
  }
  return text;
}

function parseCatalogApp(value: unknown): WebxdcCatalogApp {
  const dto = record(value, "Catalog app");
  assertText(dto.id, "Catalog app id");
  assertText(dto.version, "Catalog app version");
  if (typeof dto.sha256 !== "string" || !SHA256.test(dto.sha256)) throw new BridgeValidationError("Catalog app sha256 is invalid");
  assertSafeCount(dto.size, "Catalog app size");
  assertText(dto.licence, "Catalog app licence");
  assertText(dto.source, "Catalog app source");
  assertSafeCount(dto.minApi, "Catalog app minApi");
  assertBoolean(dto.supported, "Catalog app supported");
  // The entry's icon URL is deliberately dropped: the renderer never loads a remote icon.
  return {
    id: dto.id,
    name: localized(dto.name, "Catalog app name"),
    description: localized(dto.description, "Catalog app description"),
    version: dto.version,
    sha256: dto.sha256,
    size: dto.size,
    licence: dto.licence,
    source: dto.source,
    minApi: dto.minApi,
    supported: dto.supported,
  };
}

/**
 * Fetch and verify the catalog. Without `acknowledgeIp` an account that never confirmed the GitHub
 * notice is refused `webxdc_catalog_privacy_required` before any request leaves the device.
 */
export async function webxdcCatalogFetch(acknowledgeIp: boolean): Promise<WebxdcCatalog> {
  const dto = record(await invoke<unknown>("webxdc_catalog_fetch", { request: { acknowledgeIp } }), "Catalog");
  if (typeof dto.catalogSha256 !== "string" || !SHA256.test(dto.catalogSha256)) throw new BridgeValidationError("Catalog sha256 is invalid");
  assertText(dto.keyFingerprint, "Catalog key fingerprint");
  return {
    apps: array(dto.apps, "Catalog apps").map(parseCatalogApp),
    catalogSha256: dto.catalogSha256,
    keyFingerprint: dto.keyFingerprint,
  };
}

/** Download one app of the verified catalog; the host checks its signed size and SHA-256. */
