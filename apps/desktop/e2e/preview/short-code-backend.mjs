// Space codes for the preview (test round 1, wave 3, T41 and T29f): the commands the
// invite dialogs call (`shortCodesBridge.ts`) -- `create_space_short_code`, `space_join_link_code`,
// `space_short_codes`, `rotate_space_short_code` and `revoke_space_short_code` -- over in-memory state, answering the shapes `state/short_codes.rs`
// does; and the friend codes (R-FRIEND-1): the short one, the permanent one, and what a typed code
// stands for (`resolve_short_code`), a friend preview named after its code. A code for one person makes a real invite of the Space (`space.invites`, as
// `scoped_create_invite_link` does) and is listed only while that invite stands, as the backend
// forgets the code of a cancelled invite. A join-link code needs the Space's policy to allow links.
// In the `network-starting` world (C27) the network never comes up, so every code that needs it is
// refused as the backend refuses it before the network runs.

import { refuse } from "./scoped-context.mjs";
import { previewInvite } from "./scoped-spaces.mjs";
import { findMember } from "./scoped-state.mjs";

/** `ROOM_TARGET_INVITE_DEFAULT_LIFETIME_MS`: a targeted invite code lives thirty days. */
const INVITE_CODE_LIFETIME_MS = 30 * 24 * 60 * 60 * 1_000;
/** A join-link code lives seven days (owner decision #74 covers targeted invites only). */
const JOIN_CODE_LIFETIME_MS = 7 * 24 * 60 * 60 * 1_000;
/** The most live codes a device shares for one Space (`space_codes_full` past it). */
const MAX_CODES = 8;
/** RFC 4648 base32, as the backend shows a lookup code. */
const ALPHABET = "ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";

/**
 * The `n`th lookup code the preview makes, `YAPPERS:` and 26 base32 characters (128 bits, so the
 * last leaves two bits zero), the same every run.
 */
export function previewCode(n) {
  let seed = (n * 2654435761 + 12345) >>> 0;
  let text = "YAPPERS:";
  for (let index = 0; index < 26; index += 1) {
    seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0;
    const value = (seed >>> 27) & 31;
    text += ALPHABET[index === 25 ? value & 0b11100 : value];
  }
  return text;
}

/** Crockford base32, as the backend shows a short code. */
const CROCKFORD = "0123456789ABCDEFGHJKMNPQRSTVWXYZ";
const DAY_MS = 24 * 60 * 60 * 1_000;
/** When a short code of each lifetime made now ends; null: never. */
const SHORT_LIFETIME_MS = { day: DAY_MS, week: 7 * DAY_MS, month: 30 * DAY_MS, never: null };

/** The `n`th short code the preview makes, `XXXXX-XXXXX`, the same every run. */
export function previewShortCode(n) {
  let seed = (n * 40503 + 977) >>> 0;
  let text = "";
  for (let index = 0; index < 10; index += 1) {
    seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0;
    text += CROCKFORD[(seed >>> 27) & 31];
    if (index === 4) text += "-";
  }
  return text;
}

/** The preview's permanent friend codes. */
const PERMANENT_CODES = [previewCode(1000), previewCode(1001)];

/** A kept code as the backend answers it, without the preview's own link note. */
function publicCode(code) {
  const live = code.shortCode !== null && (code.shortCodeExpiresAtMs === null || code.shortCodeExpiresAtMs > Date.now());
  return {
    code: code.code,
    spaceId: code.spaceId,
    inviteOperationId: code.inviteOperationId,
    expiresAtMs: code.expiresAtMs,
    shortCode: live ? code.shortCode : null,
    shortCodeLifetime: code.shortCodeLifetime,
    shortCodeExpiresAtMs: live ? code.shortCodeExpiresAtMs : null,
  };
}

/** A new short code of `lifetime` (a week when none is named) on `code`. */
function giveShortCode(code, lifetime, serial) {
  const picked = lifetime ?? code.shortCodeLifetime ?? "week";
  if (!(picked in SHORT_LIFETIME_MS)) refuse("code_malformed");
  const span = SHORT_LIFETIME_MS[picked];
  code.shortCode = previewShortCode(serial);
  code.shortCodeLifetime = picked;
  code.shortCodeExpiresAtMs = span === null ? null : Date.now() + span;
}

export function shortCodeHandlers(context) {
  const codes = [];
  let made = 0;
  let shortMade = 0;
  let friendCode = "4XH2K-9MQ7R";
  let permanentCode = PERMANENT_CODES[0];

  function live(space) {
    const now = Date.now();
    return codes.filter(
      (code) =>
        code.spaceId === space.spaceId &&
        (code.expiresAtMs === null || code.expiresAtMs > now) &&
        (code.inviteOperationId === null ||
          space.invites.some(
            (invite) => invite.inviteOperationId === code.inviteOperationId && !invite.cancelled,
          )),
    );
  }

  return {
    current_friend_short_code() {
      return { accountId: context.localAccountId(), code: friendCode };
    },
    friend_short_code() {
      if (context.world.networkStarting) refuse("friend_network_unavailable");
      friendCode ??= "4XH2K-9MQ7R";
      return { code: friendCode };
    },
    rotate_friend_short_code() {
      friendCode = friendCode === "4XH2K-9MQ7R" ? "9ZZZZ-00000" : "4XH2K-9MQ7R";
      return { code: friendCode };
    },
    permanent_friend_code() {
      if (context.world.networkStarting) refuse("friend_network_unavailable");
      return { code: permanentCode };
    },
    rotate_permanent_friend_code() {
      permanentCode = permanentCode === PERMANENT_CODES[0] ? PERMANENT_CODES[1] : PERMANENT_CODES[0];
      return { code: permanentCode };
    },
    resolve_short_code(args) {
      if (context.world.networkStarting) refuse("friend_network_unavailable");
      const code = String(args.code ?? "").trim().toUpperCase();
      if (code.includes("EXP")) refuse("code_expired");
      if (code.startsWith("0")) refuse("code_not_found");
      return {
        kind: "friend",
        accountId: "7".repeat(64),
        displayName: code.includes("N0NAME") ? null : "Mira Okafor",
      };
    },
    create_space_short_code(args) {
      if (context.world.networkStarting) refuse("scoped_network_unavailable");
      const space = context.memberSpace(args.spaceId);
      context.requirePermission(space, "invite");
      if (live(space).length >= MAX_CODES) refuse("space_codes_full");
      let inviteOperationId = null;
      if (args.targetAccountId === null) {
        if (space.joinPolicy === "invite_only") refuse("scoped_rejected");
      } else {
        if (findMember(space, args.targetAccountId) !== null) refuse("scoped_rejected");
        const invite = previewInvite(context, args.targetAccountId);
        inviteOperationId = invite.inviteOperationId;
        space.invites.push(invite);
      }
      made += 1;
      const code = {
        code: previewCode(made),
        spaceId: space.spaceId,
        inviteOperationId,
        expiresAtMs: Date.now() + (args.targetAccountId === null ? JOIN_CODE_LIFETIME_MS : INVITE_CODE_LIFETIME_MS),
        shortCode: null,
        shortCodeLifetime: null,
        shortCodeExpiresAtMs: null,
      };
      shortMade += 1;
      giveShortCode(code, args.shortLifetime ?? null, shortMade);
      codes.push(code);
      return publicCode(code);
    },
    space_join_link_code(args) {
      if (context.world.networkStarting) refuse("scoped_network_unavailable");
      const space = context.memberSpace(args.spaceId);
      const kept = codes.find((code) => code.linkOperationId === args.linkOperationId);
      if (kept !== undefined) {
        if (publicCode(kept).shortCode === null) {
          shortMade += 1;
          giveShortCode(kept, args.shortLifetime ?? null, shortMade);
        }
        return publicCode(kept);
      }
      made += 1;
      const code = {
        code: previewCode(made),
        spaceId: space.spaceId,
        inviteOperationId: null,
        expiresAtMs: null,
        linkOperationId: args.linkOperationId,
        shortCode: null,
        shortCodeLifetime: null,
        shortCodeExpiresAtMs: null,
      };
      shortMade += 1;
      giveShortCode(code, args.shortLifetime ?? null, shortMade);
      codes.push(code);
      return publicCode(code);
    },
    space_short_codes(args) {
      const space = context.memberSpace(args.spaceId);
      return { codes: live(space).map(publicCode) };
    },
    rotate_space_short_code(args) {
      if (context.world.networkStarting) refuse("scoped_network_unavailable");
      const kept = codes.find((code) => code.code === args.code);
      if (kept === undefined) refuse("code_not_found");
      shortMade += 1;
      giveShortCode(kept, args.shortLifetime ?? null, shortMade);
      return publicCode(kept);
    },
    revoke_space_short_code(args) {
      const index = codes.findIndex((code) => code.code === args.code);
      if (index === -1) return { revoked: false };
      codes.splice(index, 1);
      return { revoked: true };
    },
  };
}
