export interface RecoveryRevealCopy {
  showWordsWrongPassword: string;
  showWordsUnavailable: string;
  showWordsFailed: string;
  showWordsWait: string;
}

export function recoveryRevealError(code: string, text: RecoveryRevealCopy): string {
  switch (code) {
    case "app_password_wrong": return text.showWordsWrongPassword;
    case "app_password_throttled": return text.showWordsWait;
    case "not_admin_device":
    case "root_unavailable": return text.showWordsUnavailable;
    default: return text.showWordsFailed;
  }
}
