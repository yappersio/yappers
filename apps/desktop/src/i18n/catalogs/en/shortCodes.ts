import { commandErrorMessage } from "../../commandErrors";
/**
 * The words for a short-code failure (plan slice FF1), or null for any other
 * code; People's and Spaces' error messages ask this first.
 */
export function shortCodeErrorMessage(code: string): string | null {
  return code.startsWith("code_") || ["own_friend_code", "space_codes_full", "member_friend_code_unavailable",
    "member_unreachable", "member_invite_timeout", "member_friend_requests_refused", "member_invite_busy",
    "short_code_failed"].includes(code)
    ? commandErrorMessage("en", code, "shortCodes.shortCodeErrorMessage") : null;
}

export const shortCodesMessages = {
  scanQr: "Scan QR code",
  scanFriendTitle: "Scan a friend QR code",
  scanSpaceTitle: "Scan a Space QR code",
  scanPairTitle: "Scan the new device's code",
  scanJoinTitle: "Scan the code on your other device",
  scanHint: "Point the camera at the code. Check the field before confirming.",
  scanPermissionDenied: "Camera access is needed to scan. Allow it in Android app settings, or paste the code.",
  iosScanPermissionDenied: "Camera access is needed to scan. Allow it in iOS settings, or paste the code.",
  scanTimeout: "The scanner closed after five minutes. You can open it again.",
  scanUnavailable: "The camera couldn't scan. Try again or paste the code.",
  scanUnsupported: "This QR code doesn't go here. Scan the right kind of code.",
  friendCodeTitle: "Your friend code",
  friendCodeDetail: "Anyone with this code can send you a friend request. It changes every day.",
  friendCodePreparing: "Preparing your friend code…",
  friendCodeRetry: "Try again",
  codeStepPreparing: "Preparing your code…",
  codeStepPublishing: "Publishing your code…",
  codeSlow: "This is taking longer than usual. Check your connection.",
  connecting: "Connecting to the network…",
  friendCodeQrTitle: "Friend code QR",
  friendCodeQrDetail: "This QR doesn't expire. Share it only with people you want to hear from.",
  friendLinkLabel: "Friend link",
  fullInviteShow: "Full link",
  fullInviteHide: "Hide full link",
  fullInviteDetail: "Works even when the code can't be looked up.",
  changeLink: "Change link",
  changeLinkTitle: "Change your friend link?",
  changeLinkDetail:
    "The old link and QR stop working soon. Your friends stay.",
  copyCode: "Copy code",
  copyLink: "Copy link",
  copied: "Copied",
  copyFailed: "Couldn't copy to the clipboard.",
  showQr: "Show QR",
  codeQr: (code: string) => `QR for ${code}`,
  changeCode: "Change code",
  changeCodeTitle: "Change your friend code?",
  changeCodeDetail:
    "The old code stops working soon. Your friends stay.",
  changeCodeConfirm: "Change code",
  friendFieldLabel: "Friend code or invite",
  friendFieldHint: "A friend code looks like 4XH2K-9MQ7R or starts with YAPPERS:. A long invite works too.",
  findPerson: "Find",
  previewQuestion: "Is this who you expect?",
  messageFriend: "Send message",
  previewUnnamed: "No name shared",
  friendFieldRequired: "Enter a friend code or paste an invite.",
  wrongKindInFriendField: "That's a Space code. Use it in Join with a code or link.",
  spaceFieldLabel: "Invite code or link",
  spaceFieldHint: "Paste a short code like 4XH2K-9MQ7R, a code starting with YAPPERS:, or a join link.",
  wrongKindInSpaceField: "That's a friend code. Use it in Add person.",
  memberRequestSent: (name: string) => `Friend request sent to ${name}.`,
  memberRequestFailed: (name: string) => `Couldn't send a friend request to ${name}`,
  dismiss: "Dismiss",
} as const;
