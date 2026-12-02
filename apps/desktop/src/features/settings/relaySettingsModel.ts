// The network section's rules (plan slice N1): the relay URL rules
// `hub_net::CustomRelays::parse` applies, checked before anything is sent;
// the section's draft, whose relay tests carry the field revision they
// belong to; and what the relay status reads as.

import {
  MAX_CUSTOM_RELAYS,
  relaySettingsRefusal,
  setRelaySettings,
  type RelayChoice,
  type RelaySettingInput,
  type RelaySettings,
  type RelayStatus,
  type RelayTestError,
} from "../../bridge/relaySettingsBridge";

/** The longest canonical relay URL (`RELAY_URL_BYTES` in `hub-core`). */
export const RELAY_URL_BYTES = 512;

/** The longest entry checked at all, as in `hub-net`. */
const MAX_RELAY_URL_INPUT_BYTES = 4 * RELAY_URL_BYTES;

/** Why one relay URL is refused. */
export type RelayUrlError = "invalid" | "scheme" | "too_long" | "duplicate";

/** Why a relay list is refused as a whole. */
export type RelayListError = "empty" | "too_many";

export type RelayUrlCheck =
  | { ok: true; url: string }
  | { ok: false; error: Exclude<RelayUrlError, "duplicate"> };

export type RelayListCheck =
  | { ok: true; urls: string[] }
  | { ok: false; error: RelayListError; entry: null }
  | { ok: false; error: RelayUrlError; entry: number };

function utf8Bytes(text: string): number {
  return new TextEncoder().encode(text).length;
}

/** `localhost`, or an IPv4 or IPv6 loopback address, as a URL's `hostname` spells it. */
function isLoopbackHost(hostname: string): boolean {
  return (
    hostname === "localhost" ||
    hostname === "[::1]" ||
    /^127\.\d{1,3}\.\d{1,3}\.\d{1,3}$/u.test(hostname)
  );
}

/**
 * One entry, trimmed: an `https` URL, or `http` for `localhost` or a
 * loopback address, with a host, an optional port, no user info, query or
 * fragment, and an empty or `/` path, whose canonical form fits
 * {@link RELAY_URL_BYTES}. Answers the canonical URL.
 */
export function checkRelayUrl(text: string): RelayUrlCheck {
  const trimmed = text.trim();
  if (utf8Bytes(trimmed) > MAX_RELAY_URL_INPUT_BYTES) return { ok: false, error: "too_long" };
  let url: URL;
  try {
    url = new URL(trimmed);
  } catch {
    return { ok: false, error: "invalid" };
  }
  const schemeAllowed =
    url.protocol === "https:" || (url.protocol === "http:" && isLoopbackHost(url.hostname));
  if (!schemeAllowed) return { ok: false, error: "scheme" };
  // An empty query or fragment still leaves its delimiter in `href`.
  const malformed =
    url.hostname === "" ||
    url.username !== "" ||
    url.password !== "" ||
    url.href.includes("?") ||
    url.href.includes("#") ||
    url.pathname !== "/";
  if (malformed) return { ok: false, error: "invalid" };
  if (utf8Bytes(url.href) > RELAY_URL_BYTES) return { ok: false, error: "too_long" };
  return { ok: true, url: url.href };
}

/**
 * `text` with a scheme when the person typed a bare host (`relay.example.org`, `localhost:3340`):
 * `http://` for `localhost` or a loopback address, `https://` for any other host. Text that
 * already names a scheme, or that is no host at all, is returned trimmed, for
 * {@link checkRelayUrl} to judge. The rules themselves stay those of `hub-net`.
 */
export function withRelayScheme(text: string): string {
  const trimmed = text.trim();
  if (trimmed === "" || trimmed.includes("://")) return trimmed;
  const host = /^(\[[0-9a-fA-F:.]+\]|[^/:?#\s]+)(:\d{1,5})?\/?$/u.exec(trimmed)?.[1];
  if (host === undefined) return trimmed;
  const loopback = isLoopbackHost(host.toLowerCase());
  if (!loopback && !host.includes(".") && !host.startsWith("[")) return trimmed;
  return `${loopback ? "http" : "https"}://${trimmed}`;
}

/** One to {@link MAX_CUSTOM_RELAYS} entries, each passing {@link checkRelayUrl} and differing from every earlier one. */
export function checkRelayUrls(texts: readonly string[]): RelayListCheck {
  if (texts.length === 0) return { ok: false, error: "empty", entry: null };
  if (texts.length > MAX_CUSTOM_RELAYS) return { ok: false, error: "too_many", entry: null };
  const urls: string[] = [];
  for (const [entry, text] of texts.entries()) {
    const checked = checkRelayUrl(withRelayScheme(text));
    if (!checked.ok) return { ok: false, error: checked.error, entry };
    if (urls.includes(checked.url)) return { ok: false, error: "duplicate", entry };
    urls.push(checked.url);
  }
  return { ok: true, urls };
}

/** The host (and port) a relay URL names, for status lines and notices. */
export function relayHost(url: string): string {
  try {
    return new URL(url).host;
  } catch {
    return url;
  }
}

/** Of a status held and one just received, the newer: the higher `seq`, whichever way each came. */
export function latestRelayStatus(held: RelayStatus | null, received: RelayStatus): RelayStatus {
  return held === null || received.seq > held.seq ? received : held;
}

/** What the status line says, before its wording. */
export type RelayStatusLine =
  | { kind: "local_only" }
  | { kind: "off" }
  | { kind: "default" }
  | { kind: "connecting" }
  | { kind: "custom"; host: string }
  | { kind: "space"; host: string }
  | { kind: "space_connecting" }
  | { kind: "fallback_connecting" }
  | { kind: "last_resort" }
  | { kind: "fallen_back" };

export function relayStatusLine(status: RelayStatus, applies: boolean): RelayStatusLine {
  if (!applies) return { kind: "local_only" };
  // Wave R3: n0's public relays stand in for every relay of ours.
  if (status.lastResort === true && status.kind !== "off") return { kind: "last_resort" };
  switch (status.kind) {
    case "off":
      return { kind: "off" };
    case "default":
      return { kind: "default" };
    case "custom_connecting":
      return { kind: "connecting" };
    case "fallback_connecting":
      // Whether the user's relay is down is only known once a probe says so.
      return { kind: "fallback_connecting" };
    case "custom":
      return { kind: "custom", host: relayHost(status.home ?? "") };
    case "space":
      return { kind: "space", host: relayHost(status.home ?? "") };
    case "space_connecting":
      return { kind: "space_connecting" };
    case "fallen_back":
      return { kind: "fallen_back" };
  }
}

/** The status line's dot: relays in use, on their way, standing in, or none in use. */
export type RelayStatusTone = "positive" | "busy" | "warning" | "neutral";

export function relayStatusTone(line: RelayStatusLine): RelayStatusTone {
  switch (line.kind) {
    case "default":
    case "custom":
    case "space":
      return "positive";
    case "connecting":
    case "space_connecting":
    case "fallback_connecting":
      return "busy";
    case "fallen_back":
    case "last_resort":
      return "warning";
    case "local_only":
    case "off":
      return "neutral";
  }
}

// -- The section's draft --

/** A relay field's last test, for the text it had at `revision`. */
export type RelayFieldTest =
  | { kind: "idle" }
  | { kind: "testing" }
  | { kind: "connected"; connectMs: number }
  | { kind: "refused"; error: Exclude<RelayUrlError, "duplicate"> }
  | { kind: "failed"; error: RelayTestError; code?: string };

export interface RelayField {
  /** Stable for the field's life, never reused. */
  id: number;
  text: string;
  /** Grows with every edit, so a test of an older text is dropped. */
  revision: number;
  test: RelayFieldTest;
}

export interface RelayDraft {
  choice: RelayChoice;
  fields: RelayField[];
  nextId: number;
}

export type RelayDraftAction =
  | { type: "choose"; choice: RelayChoice }
  | { type: "edit"; id: number; text: string }
  | { type: "add" }
  | { type: "remove"; id: number }
  | { type: "test"; id: number; revision: number; test: RelayFieldTest }
  | { type: "reset"; settings: RelaySettings }
  /** A community list relay ticked (`on`) or unticked: the same fields a typed relay fills. */
  | { type: "use_listed"; url: string; on: boolean };

const IDLE: RelayFieldTest = { kind: "idle" };

/** The draft `settings` reads as, its fields numbered from `firstId`; one empty field when there is no custom relay. */
export function toRelayDraft(settings: RelaySettings, firstId = 0): RelayDraft {
  const texts = settings.urls.length > 0 ? settings.urls : [""];
  return {
    choice: settings.choice,
    fields: texts.map((text, index) => ({ id: firstId + index, text, revision: 0, test: IDLE })),
    nextId: firstId + texts.length,
  };
}

function updateField(
  draft: RelayDraft,
  id: number,
  update: (field: RelayField) => RelayField,
): RelayDraft {
  if (!draft.fields.some((field) => field.id === id)) return draft;
  return {
    ...draft,
    fields: draft.fields.map((field) => (field.id === id ? update(field) : field)),
  };
}

/** One change to the draft; a test result for a removed field, or for an older text of its field, is dropped. */
export function relayDraftReducer(draft: RelayDraft, action: RelayDraftAction): RelayDraft {
  switch (action.type) {
    case "choose":
      return { ...draft, choice: action.choice };
    case "edit":
      return updateField(draft, action.id, (field) => ({
        ...field,
        text: action.text,
        revision: field.revision + 1,
        test: IDLE,
      }));
    case "add":
      if (draft.fields.length >= MAX_CUSTOM_RELAYS) return draft;
      return {
        ...draft,
        fields: [...draft.fields, { id: draft.nextId, text: "", revision: 0, test: IDLE }],
        nextId: draft.nextId + 1,
      };
    case "remove":
      if (draft.fields.length <= 1) return draft;
      return { ...draft, fields: draft.fields.filter((field) => field.id !== action.id) };
    case "test":
      return updateField(draft, action.id, (field) =>
        field.revision === action.revision ? { ...field, test: action.test } : field,
      );
    case "reset":
      return toRelayDraft(action.settings, draft.nextId);
    case "use_listed":
      return action.on ? useListedRelay(draft, action.url) : dropListedRelay(draft, action.url);
  }
}

/** The canonical URL a field's text names, else `null`. */
function fieldUrl(field: RelayField): string | null {
  const checked = checkRelayUrl(withRelayScheme(field.text));
  return checked.ok ? checked.url : null;
}

/** The canonical URLs the draft's custom fields name; none while the draft chooses the default. */
export function draftRelayUrls(draft: RelayDraft): string[] {
  if (draft.choice !== "custom") return [];
  return draft.fields.flatMap((field) => {
    const url = fieldUrl(field);
    return url === null ? [] : [url];
  });
}

/** Whether one more listed relay fits beside the draft's filled fields. */
export function draftHasRoomForRelay(draft: RelayDraft): boolean {
  const filled = draft.choice === "custom" ? draft.fields.filter((field) => field.text.trim() !== "").length : 0;
  return filled < MAX_CUSTOM_RELAYS;
}

/**
 * Ticking a listed relay: the draft chooses custom relays and names `url` in its first empty
 * field, or a new one. A draft that already names it only switches to custom; one with no room
 * left is unchanged (the box says why). Saving then takes the usual path: probe, restart warning.
 */
function useListedRelay(draft: RelayDraft, url: string): RelayDraft {
  const custom = draft.choice === "custom";
  const fields = custom ? draft.fields : [];
  if (fields.some((field) => fieldUrl(field) === url)) return { ...draft, choice: "custom" };
  if (!draftHasRoomForRelay(draft)) return draft;
  const empty = fields.findIndex((field) => field.text.trim() === "");
  if (empty >= 0) {
    return {
      ...draft,
      choice: "custom",
      fields: fields.map((field, index) =>
        index === empty ? { ...field, text: url, revision: field.revision + 1, test: IDLE } : field,
      ),
    };
  }
  return {
    choice: "custom",
    fields: [...fields, { id: draft.nextId, text: url, revision: 0, test: IDLE }],
    nextId: draft.nextId + 1,
  };
}

/**
 * Unticking a listed relay: every field naming `url` goes. When no filled field is left the
 * draft returns to the default relays, as a person clearing their last relay would choose.
 */
function dropListedRelay(draft: RelayDraft, url: string): RelayDraft {
  if (draft.choice !== "custom") return draft;
  const fields = draft.fields.filter((field) => fieldUrl(field) !== url);
  if (fields.length === draft.fields.length) return draft;
  if (fields.every((field) => field.text.trim() === "")) {
    return {
      choice: "default",
      fields: [{ id: draft.nextId, text: "", revision: 0, test: IDLE }],
      nextId: draft.nextId + 1,
    };
  }
  return { ...draft, fields };
}

// -- Applying the draft --

/**
 * Why the last save did not take: a field or the list broke the rules (checked here or by the
 * backend), the relay at `entry` did not answer the backend's probe, or the backend refused with
 * another code.
 */
export type RelayApplyError =
  | { kind: "field"; entry: number; error: RelayUrlError }
  | { kind: "unreachable"; entry: number }
  | { kind: "list"; error: RelayListError }
  | { kind: "refused"; code: string };

export type RelayApplyOutcome =
  | { kind: "applied"; settings: RelaySettings }
  | { kind: "rejected"; error: RelayApplyError };

const REFUSED_URL_CODES: Readonly<Record<string, RelayUrlError>> = {
  relay_url_invalid: "invalid",
  relay_url_scheme: "scheme",
  relay_url_too_long: "too_long",
  relay_url_duplicate: "duplicate",
};

const REFUSED_LIST_CODES: Readonly<Record<string, RelayListError>> = {
  relay_urls_empty: "empty",
  relay_urls_too_many: "too_many",
};

/** A `set_relay_settings` rejection as the section shows it. */
export function relayApplyError(rejection: unknown): RelayApplyError {
  const { code, entry } = relaySettingsRefusal(rejection);
  if (code === "relay_unreachable" && entry !== null) return { kind: "unreachable", entry };
  const urlError = REFUSED_URL_CODES[code];
  if (urlError !== undefined && entry !== null) return { kind: "field", entry, error: urlError };
  const listError = REFUSED_LIST_CODES[code];
  if (listError !== undefined) return { kind: "list", error: listError };
  return { kind: "refused", code };
}

/** The command input `draft` asks for, its URLs checked first. */
export function relaySettingInput(
  draft: RelayDraft,
): { ok: true; input: RelaySettingInput } | { ok: false; error: RelayApplyError } {
  if (draft.choice === "default") return { ok: true, input: { choice: "default" } };
  const checked = checkRelayUrls(draft.fields.map((field) => field.text));
  if (checked.ok) return { ok: true, input: { choice: "custom", urls: checked.urls } };
  return {
    ok: false,
    error:
      checked.entry === null
        ? { kind: "list", error: checked.error }
        : { kind: "field", entry: checked.entry, error: checked.error },
  };
}

/**
 * Whether applying `draft` changes what `settings` hold, so restarts a running network: the
 * choice differs, or the custom relays do (their order counts). A draft that breaks the rules is
 * never sent, so it changes nothing.
 */
export function relayDraftChanges(draft: RelayDraft, settings: RelaySettings): boolean {
  const input = relaySettingInput(draft);
  if (!input.ok) return false;
  if (input.input.choice !== settings.choice) return true;
  return (
    input.input.choice === "custom" &&
    (input.input.urls.length !== settings.urls.length ||
      input.input.urls.some((url, index) => url !== settings.urls[index]))
  );
}

/**
 * Whether `draft` says something other than `settings`, so Save has something to do: what
 * `relayDraftChanges` counts, and any custom draft that breaks the rules (Save then names why).
 */
export function relayDraftDirty(draft: RelayDraft, settings: RelaySettings): boolean {
  return !relaySettingInput(draft).ok || relayDraftChanges(draft, settings);
}

/** Whether applying `draft` removes the custom relays `settings` hold (the default keeps none). */
export function relayDraftDropsCustom(draft: RelayDraft, settings: RelaySettings): boolean {
  return draft.choice === "default" && settings.urls.length > 0;
}

/** Applies `draft` through `apply` (the bridge's `setRelaySettings`); a draft that breaks the rules is never sent. */
export async function applyRelayDraft(
  draft: RelayDraft,
  apply: (input: RelaySettingInput) => Promise<RelaySettings> = setRelaySettings,
): Promise<RelayApplyOutcome> {
  const input = relaySettingInput(draft);
  if (!input.ok) return { kind: "rejected", error: input.error };
  try {
    return { kind: "applied", settings: await apply(input.input) };
  } catch (rejection) {
    return { kind: "rejected", error: relayApplyError(rejection) };
  }
}
