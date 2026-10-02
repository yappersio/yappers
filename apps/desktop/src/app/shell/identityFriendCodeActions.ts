import { writeClipboardText } from "../../shared/browser/writeClipboardText";

export interface IdentityCodeSnapshot {
  accountId: string;
  code: string | null;
  sharing: boolean;
}

/** Begins a ready-value clipboard write in the press, rechecking sharing and account at both ends. */
export async function copyIdentityFriendCode(accountId: string, code: string,
  read: () => IdentityCodeSnapshot, write: (value: string) => Promise<boolean> = writeClipboardText):
  Promise<"copied" | "failed" | "stale"> {
  const valid = () => {
    const now = read();
    return !now.sharing && now.accountId === accountId && now.code === code;
  };
  if (!valid()) return "stale";
  try {
    const copied = await write(code);
    if (!valid()) return "stale";
    return copied ? "copied" : "failed";
  } catch {
    return valid() ? "failed" : "stale";
  }
}
