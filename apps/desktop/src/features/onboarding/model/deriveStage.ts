import type {
  AccountSnapshot,
  JoinerPairingSnapshot,
} from "../../../bridge/backend";
import type { LoadState } from "../../../state/canonical/canonicalStore";

type PairingStage<
  State extends JoinerPairingSnapshot["state"],
  Kind extends string,
> = {
  kind: Kind;
  pairing: Extract<JoinerPairingSnapshot, { state: State }>;
};

export type UninitializedOnboardingStage =
  | { kind: "entry" }
  | { kind: "import" }
  | PairingStage<"waiting", "pairing_waiting">
  | PairingStage<"catching_up", "pairing_catching_up">
  | PairingStage<"installing", "pairing_installing">
  | PairingStage<"cancelling", "pairing_cancelling">
  | PairingStage<"discard_required", "pairing_discard_required">
  | PairingStage<"recovery", "pairing_recovery">
  | PairingStage<"failed", "pairing_failed">;

export type OnboardingStage =
  | { kind: "startup_loading" }
  | { kind: "startup_error"; code: string }
  | UninitializedOnboardingStage
  | { kind: "backup_resume"; accountId: string }
  | { kind: "backup_reveal"; accountId: string }
  | {
      kind: "account_recovery";
      account: Extract<AccountSnapshot, { state: "recovery_required" }>;
    }
  | { kind: "product"; accountId: string };

export interface LocalOnboardingState {
  entrySubstep: "entry" | "import";
  backupSessionAccountId: string | null;
}

export function deriveOnboardingStage(
  state: LoadState,
  local: LocalOnboardingState,
): OnboardingStage {
  if (state.kind === "loading") {
    return { kind: "startup_loading" };
  }
  if (state.kind === "error") {
    return { kind: "startup_error", code: state.code };
  }

  const { account } = state.snapshot;
  switch (account.state) {
    case "uninitialized":
      return deriveUninitializedStage(account.pairing, local.entrySubstep);
    case "ready":
      if (!account.backupPending) {
        return { kind: "product", accountId: account.accountId };
      }
      return local.backupSessionAccountId === account.accountId
        ? { kind: "backup_reveal", accountId: account.accountId }
        : { kind: "backup_resume", accountId: account.accountId };
    case "recovery_required":
      return { kind: "account_recovery", account };
    default:
      return assertNever(account);
  }
}

export function isUninitializedOnboardingStage(
  stage: OnboardingStage,
): stage is UninitializedOnboardingStage {
  switch (stage.kind) {
    case "entry":
    case "import":
    case "pairing_waiting":
    case "pairing_catching_up":
    case "pairing_installing":
    case "pairing_cancelling":
    case "pairing_discard_required":
    case "pairing_recovery":
    case "pairing_failed":
      return true;
    case "startup_loading":
    case "startup_error":
    case "backup_resume":
    case "backup_reveal":
    case "account_recovery":
    case "product":
      return false;
    default:
      return assertNever(stage);
  }
}

function deriveUninitializedStage(
  pairing: JoinerPairingSnapshot | null,
  entrySubstep: LocalOnboardingState["entrySubstep"],
): UninitializedOnboardingStage {
  if (pairing === null) {
    return { kind: entrySubstep };
  }

  switch (pairing.state) {
    case "waiting":
      return { kind: "pairing_waiting", pairing };
    case "catching_up":
      return { kind: "pairing_catching_up", pairing };
    case "installing":
      return { kind: "pairing_installing", pairing };
    case "cancelling":
      return { kind: "pairing_cancelling", pairing };
    case "discard_required":
      return { kind: "pairing_discard_required", pairing };
    case "recovery":
      return { kind: "pairing_recovery", pairing };
    case "failed":
      return { kind: "pairing_failed", pairing };
    default:
      return assertNever(pairing);
  }
}

function assertNever(value: never): never {
  throw new Error(`Unhandled onboarding state: ${String(value)}`);
}
