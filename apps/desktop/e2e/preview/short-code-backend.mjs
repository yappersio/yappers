// Space short codes for the preview (test round 1, wave 3, T41 and T29f): the three commands the
// invite dialog calls (`shortCodesBridge.ts`) -- `create_space_short_code`, `space_short_codes` and
// `revoke_space_short_code` -- over in-memory state, answering the shapes `state/short_codes.rs`
// does; and the friend codes (R-FRIEND-1): the short one, the permanent one, and what a typed code
// stands for (`resolve_short_code`), a friend preview named after its code. A code for one person makes a real invite of the Space (`space.invites`, as
// `scoped_create_invite_link` does) and is listed only while that invite stands, as the backend
// forgets the code of a cancelled invite. A join-link code needs the Space's policy to allow links.
// In the `network-starting` world (C27) the network never comes up, so every code that needs it is
// refused as the backend refuses it before the network runs.

import { refuse } from "./scoped-context.mjs";
import { previewInvite } from "./scoped-spaces.mjs";
import { findMember } from "./scoped-state.mjs";

/** `ROOM_TARGET_INVITE_DEFAULT_LIFETIME_MS`: a code lives as long as an invite. */
const CODE_LIFETIME_MS = 7 * 24 * 60 * 60 * 1_000;
/** The most live codes a device shares for one Space (`space_codes_full` past it). */
const MAX_CODES = 8;
/** Crockford base32, as the backend shows a code. */
const ALPHABET = "0123456789ABCDEFGHJKMNPQRSTVWXYZ";

/** The `n`th code the preview makes, `XXXXX-XXXXX`, the same every run. */
export function previewCode(n) {
  let seed = (n * 2654435761 + 12345) >>> 0;
  let text = "";
  for (let index = 0; index < 10; index += 1) {
    seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0;
    text += ALPHABET[(seed >>> 27) & 31];
    if (index === 4) text += "-";
  }
  return text;
}

/** The preview's permanent friend codes: `yapcode1:` and 70 base64url characters. */
const PERMANENT_CODES = [`yapcode1:${"Yp".repeat(35)}`, `yapcode1:${"Qz".repeat(35)}`];

export function shortCodeHandlers(context) {
  const codes = [];
  let made = 0;
  let friendCode = "4XH2K-9MQ7R";
  let permanentCode = PERMANENT_CODES[0];

  function live(space) {
    const now = Date.now();
    return codes.filter(
      (code) =>
        code.spaceId === space.spaceId &&
        code.expiresAtMs > now &&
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
        expiresAtMs: Date.now() + CODE_LIFETIME_MS,
      };
      codes.push(code);
      return { ...code };
    },
    space_short_codes(args) {
      const space = context.memberSpace(args.spaceId);
      return { codes: live(space).map((code) => ({ ...code })) };
    },
    revoke_space_short_code(args) {
      const index = codes.findIndex((code) => code.code === args.code);
      if (index === -1) return { revoked: false };
      codes.splice(index, 1);
      return { revoked: true };
    },
  };
}
