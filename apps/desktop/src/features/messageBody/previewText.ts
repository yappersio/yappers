// One line of a chat list's preview: the message text with every capability
// in it read as words. A Space invite or join link is an invite link; a lookup
// code is an invite in a group (a Space's own code is how people join there)
// and a plain code in a direct chat, where the same `YAPPERS:` prefix may
// carry a friend code or a Space invite, so neither name would be honest. The
// `yapp.contact/#` spelling takes the friend code's words.

import { withoutLookupCodes } from "./lookupCodes";
import { withoutSpaceLinks } from "./spaceLinks";

export interface PreviewLabels {
  /** A Space invite, join link or the Space code sent in a channel. */
  inviteLink: string;
  /** A raw lookup code in a direct chat, where it may name a friend or a Space. */
  code: string;
  /** The `yapp.contact/#` spelling: the friend code's words. */
  friendCode: string;
}

/** `text` as a chat preview; `direct` is a one-to-one chat rather than a group. */
export function withoutPreviewSecrets(text: string, labels: PreviewLabels, direct: boolean): string {
  const withoutLinks = withoutSpaceLinks(text, labels.inviteLink);
  return withoutLookupCodes(withoutLinks, {
    code: direct ? labels.code : labels.inviteLink,
    friendCode: labels.friendCode,
  });
}
