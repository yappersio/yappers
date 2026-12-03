import { BridgeValidationError } from "./commandErrors";
import type { ContactSnapshot, ContactProfileSnapshot } from "./contactsBridge";
import {
  assertBoolean, assertClosedValue, assertOptionalScopedId, assertOptionalString,
  assertSafeCount, assertScopedId, assertShortId, exactKeys, record,
} from "./scopedValidation";

export function parseContactProfile(value: unknown): ContactProfileSnapshot {
  const profile = record(value, "Contact profile");
  const keys = [
    "displayName", "about", "status", "hasAvatar", "photoHash", "banner",
    "automated", "revision",
  ];
  const optional = ["acceptsPokes", "aiOperated"].filter((key) => Object.hasOwn(profile, key));
  exactKeys(profile, [...keys, ...optional], "Contact profile");
  if (typeof profile.displayName !== "string") {
    throw new BridgeValidationError("Profile name is invalid");
  }
  for (const key of ["about", "status", "banner"]) assertOptionalString(profile[key], key);
  assertBoolean(profile.hasAvatar, "Profile avatar");
  assertBoolean(profile.automated, "Profile automated");
  assertOptionalScopedId(profile.photoHash, "Profile photo");
  if (profile.revision !== null) assertSafeCount(profile.revision, "Profile revision");
  if (profile.acceptsPokes !== undefined) assertBoolean(profile.acceptsPokes, "Profile pokes");
  if (profile.aiOperated !== undefined) assertBoolean(profile.aiOperated, "Profile AI-operated");
  return {
    ...(profile as unknown as ContactProfileSnapshot),
    acceptsPokes: profile.acceptsPokes === true,
    ...(profile.aiOperated === true ? { aiOperated: true } : {}),
  };
}

export function parseContact(value: unknown): ContactSnapshot {
  const contact = record(value, "Contact");
  exactKeys(contact, ["accountId", "state", "requestId", "profile", "canAccept", "canIgnore",
    "canBlock"], "Contact");
  assertScopedId(contact.accountId, "Contact account");
  assertClosedValue(contact.state, ["pending", "ignored", "accepted", "blocked", "restoring"], "Contact state");
  if (contact.requestId !== null) assertShortId(contact.requestId, "Contact request");
  if (contact.profile !== null) parseContactProfile(contact.profile);
  for (const key of ["canAccept", "canIgnore", "canBlock"]) assertBoolean(contact[key], key);
  return contact as unknown as ContactSnapshot;
}
