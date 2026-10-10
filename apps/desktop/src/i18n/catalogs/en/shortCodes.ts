/**
 * The words for a short-code failure (plan slice FF1), or null for any other
 * code; People's and Spaces' error messages ask this first.
 */
export function shortCodeErrorMessage(code: string): string | null {
  switch (code) {
    case "code_malformed":
      return "That isn't a code. A code has 10 letters and digits, like 4XH2K-9MQ7R.";
    case "code_not_found":
      return "No one shares this code. Check it and try again.";
    case "code_expired":
      return "This code has expired. Ask for a new one.";
    case "code_unreachable":
      return "The code registry can't be reached right now. Try again.";
    case "code_wrong_kind":
      return "This code is for something else: friend codes go in Add person, Space codes in Join.";
    case "own_friend_code":
      return "That's your own code.";
    case "code_target_changed":
      return "This code now leads somewhere else. Look it up again.";
    case "space_codes_full":
      return "You share too many invite codes. Revoke one you no longer need.";
    case "member_friend_code_unavailable":
      return "They don't share a friend code yet. Ask them for their code.";
    case "short_code_failed":
      return "The code couldn't be used. Try again.";
    default:
      return null;
  }
}

export const shortCodesMessages = {
  scanQr: "Scan QR code",
  scanFriendTitle: "Scan a friend QR code",
  scanSpaceTitle: "Scan a Space QR code",
  scanPairTitle: "Scan the joining device's QR code",
  scanHint: "Point the camera at the QR code. Review the filled field before confirming.",
  scanPermissionDenied: "Camera access is needed to scan. Allow it in Android app settings, or paste the code.",
  iosScanPermissionDenied: "Camera access is needed to scan. Allow it in iOS settings, or paste the code.",
  scanTimeout: "The scanner closed after five minutes. You can open it again.",
  scanUnavailable: "The camera couldn't scan. Try again or paste the code.",
  scanUnsupported: "This QR code doesn't belong in this field. Scan the matching friend, Space or device code.",
  friendCodeTitle: "Your friend code",
  friendCodeDetail: "Anyone with this code can send you a friend request. It changes every day.",
  friendCodePreparing: "Preparing your friend code…",
  friendCodeRetry: "Try again",
  connecting: "Connecting…",
  friendCodeQrTitle: "Friend code QR",
  friendCodeQrDetail: "This QR doesn't expire. Share it only with people you want to hear from.",
  friendLinkLabel: "Friend link",
  changeLink: "Change link",
  changeLinkTitle: "Change your friend link?",
  changeLinkDetail:
    "Your current link and QR stop working within a few minutes, so anyone who has them needs the new ones. Your friends stay.",
  copyCode: "Copy code",
  copied: "Copied",
  copyFailed: "Couldn't copy to the clipboard.",
  showQr: "Show QR",
  codeQr: (code: string) => `QR for ${code}`,
  changeCode: "Change code",
  changeCodeTitle: "Change your friend code?",
  changeCodeDetail:
    "Your current code stops working within a few minutes, so anyone who has it needs the new one. Your friends stay.",
  changeCodeConfirm: "Change code",
  friendFieldLabel: "Friend code or invite",
  friendFieldHint: "A friend code looks like 4XH2K-9MQ7R. A friend link or long invite works too.",
  findPerson: "Find",
  previewQuestion: "Is this who you expect?",
  previewUnnamed: "No name shared",
  friendFieldRequired: "Enter a friend code or paste an invite.",
  wrongKindInFriendField: "That's a Space code. Use it in Join with a code or link.",
  spaceFieldLabel: "Invite code or link",
  spaceFieldHint: "A code looks like 7K2P9-QXMAB. A long invite or join link works too.",
  wrongKindInSpaceField: "That's a friend code. Use it in Add person.",
  memberRequestSent: (name: string) => `Friend request sent to ${name}.`,
  memberRequestFailed: (name: string) => `Couldn't send a friend request to ${name}`,
  dismiss: "Dismiss",
} as const;
