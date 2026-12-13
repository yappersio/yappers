import { describe, expect, it } from "vitest";

import type {
  AppSnapshot,
  JoinerPairingSnapshot,
} from "../../../bridge/backend";
import { createCanonicalStore } from "../../../state/canonical/canonicalStore";
import {
  deriveOnboardingStage,
  startsOnboardingJourney,
  type LocalOnboardingState,
} from "./deriveStage";

const localEntry: LocalOnboardingState = {
  entrySubstep: "entry",
  backupSessionAccountId: null,
};

const pairingCases: ReadonlyArray<{
  pairing: JoinerPairingSnapshot;
  kind:
    | "pairing_waiting"
    | "pairing_comparing"
    | "pairing_catching_up"
    | "pairing_installing"
    | "pairing_cancelling"
    | "pairing_discard_required"
    | "pairing_recovery"
    | "pairing_failed";
}> = [
  {
    pairing: {
      session_id: "session-a",
      state: "waiting",
      replaced_previous_session: false, pairing_code: "code", short_code: null,
      expires_at_ms: 4,
    },
    kind: "pairing_waiting",
  },
  {
    pairing: {
      session_id: "session-a",
      state: "comparing",
      words: ["merge", "live", "lumber", "hard"],
      approver_account_id: "a".repeat(64),
      approver_display_name: null,
      expires_at_ms: 4,
      confirmed: false,
    },
    kind: "pairing_comparing",
  },
  { pairing: { session_id: "session-a", state: "catching_up" }, kind: "pairing_catching_up" },
  { pairing: { session_id: "session-a", state: "installing" }, kind: "pairing_installing" },
  { pairing: { session_id: "session-a", state: "cancelling" }, kind: "pairing_cancelling" },
  { pairing: { session_id: "session-a", state: "discard_required", discard_started: false, reason: "interrupted" }, kind: "pairing_discard_required" },
  {
    pairing: {
      session_id: "session-a",
      state: "recovery",
      history_unavailable: true, bootstrap_pending: false,
      reason: "source_unavailable",
    },
    kind: "pairing_recovery",
  },
  {
    pairing: { session_id: "session-a", state: "failed", reason: "interrupted" },
    kind: "pairing_failed",
  },
];

describe("startsOnboardingJourney", () => {
  const none = new Set<string>();
  const settled = new Set(["account-a"]);

  it("opens a journey for every stage before the product", () => {
    expect(startsOnboardingJourney({ kind: "entry" }, none)).toBe(true);
    expect(startsOnboardingJourney({ kind: "import" }, none)).toBe(true);
    expect(startsOnboardingJourney(
      { kind: "pairing_installing", pairing: { session_id: "s", state: "installing" } }, none)).toBe(true);
    for (const kind of ["backup_resume", "backup_reveal", "profile_required"] as const) {
      expect(startsOnboardingJourney({ kind, accountId: "account-a" }, none)).toBe(true);
    }
  });

  it("opens none for an account that already reached the product (0.0.1 test #117)", () => {
    for (const kind of ["backup_resume", "backup_reveal", "profile_required"] as const) {
      expect(startsOnboardingJourney({ kind, accountId: "account-a" }, settled)).toBe(false);
      expect(startsOnboardingJourney({ kind, accountId: "account-b" }, settled)).toBe(true);
    }
  });

  it("opens none outside onboarding", () => {
    expect(startsOnboardingJourney({ kind: "startup_loading" }, none)).toBe(false);
    expect(startsOnboardingJourney({ kind: "startup_error", code: "x" }, none)).toBe(false);
    expect(startsOnboardingJourney({ kind: "product", accountId: "account-a" }, none)).toBe(false);
  });
});

describe("deriveOnboardingStage", () => {
  it("keeps startup and startup failure outside product state", () => {
    expect(deriveOnboardingStage({ kind: "loading" }, localEntry)).toEqual({
      kind: "startup_loading",
    });
    expect(
      deriveOnboardingStage(
        { kind: "error", code: "backend_unavailable" },
        localEntry,
      ),
    ).toEqual({
      kind: "startup_error",
      code: "backend_unavailable",
    });
  });

  it("enters product for a ready account regardless of network state", () => {
    for (const networkState of [
      "unconfigured",
      "waiting_for_account",
      "starting",
      "ready",
      "error",
      "stopped",
    ] as const) {
      const stage = deriveOnboardingStage(
        { kind: "ready", snapshot: readySnapshot(10, false, networkState) },
        localEntry,
      );
      expect(stage).toEqual({ kind: "product", accountId: "account-id" });
    }
  });

  it("lets a words restore reach RestoreOwner before the sibling profile arrives", () => {
    const snapshot = readySnapshot(10, false, "starting");
    if (snapshot.account.state !== "ready") throw new Error("ready");
    snapshot.account.restoredAtMs = 1_790_000_000_000;
    const saved = snapshot.account.profile;
    snapshot.account.profile = null;
    expect(deriveOnboardingStage({ kind: "ready", snapshot }, localEntry).kind).toBe("product");
    snapshot.account.profile = saved;
    expect(deriveOnboardingStage({ kind: "ready", snapshot }, localEntry).kind).toBe("product");
  });

  it("asks a newly initialized account without a display name for one", () => {
    const snapshot = readySnapshot(10, false, "ready");
    const named = snapshot.account.state === "ready" ? snapshot.account : null;
    if (named === null) throw new Error("ready");
    for (const profile of [null, { ...named.profile!, displayName: "" }, { ...named.profile!, displayName: "  " }]) {
      const stage = deriveOnboardingStage(
        { kind: "ready", snapshot: { ...snapshot, account: { ...named, profile } } },
        localEntry,
      );
      expect(stage).toEqual({ kind: "profile_required", accountId: "account-id" });
    }
    // The backup comes first; the name after it.
    const pending = readySnapshot(10, true, "ready");
    if (pending.account.state === "ready") pending.account.profile = null;
    expect(deriveOnboardingStage({ kind: "ready", snapshot: pending }, localEntry).kind).toBe("backup_resume");
  });

  it("waits for an incomplete hosted recovery before asking for a name", () => {
    const snapshot = readySnapshot(10, false, "ready");
    if (snapshot.account.state !== "ready") throw new Error("ready");
    snapshot.account.profile = null;
    snapshot.account.mailboxRecovery = { retrying: true, reason: "mailbox_unavailable" };
    expect(deriveOnboardingStage({ kind: "ready", snapshot }, localEntry)).toEqual({
      kind: "product",
      accountId: "account-id",
    });
  });

  it("resumes pending backup unless matching mounted words exist", () => {
    const state = {
      kind: "ready",
      snapshot: readySnapshot(10, true, "starting"),
    } as const;

    expect(deriveOnboardingStage(state, localEntry)).toEqual({
      kind: "backup_resume",
      accountId: "account-id",
    });
    expect(
      deriveOnboardingStage(state, {
        ...localEntry,
        backupSessionAccountId: "other-account",
      }),
    ).toEqual({
      kind: "backup_resume",
      accountId: "account-id",
    });
    expect(
      deriveOnboardingStage(state, {
        ...localEntry,
        backupSessionAccountId: "account-id",
      }),
    ).toEqual({
      kind: "backup_reveal",
      accountId: "account-id",
    });
  });

  it("keeps account recovery blocking even with a local backup session", () => {
    const snapshot = readySnapshot(10, true, "ready");
    snapshot.account = {
      state: "recovery_required",
      accountId: "account-id",
      deviceId: "device-id",
      deviceGeneration: 1,
      backupPending: true,
    };

    expect(
      deriveOnboardingStage(
        { kind: "ready", snapshot },
        {
          entrySubstep: "import",
          backupSessionAccountId: "account-id",
        },
      ).kind,
    ).toBe("account_recovery");
  });

  it("uses local entry substep only when no pairing state exists", () => {
    const state = {
      kind: "ready",
      snapshot: uninitializedSnapshot(3, null),
    } as const;

    expect(deriveOnboardingStage(state, localEntry)).toEqual({ kind: "entry" });
    expect(
      deriveOnboardingStage(state, {
        ...localEntry,
        entrySubstep: "import",
      }),
    ).toEqual({ kind: "import" });
  });

  it.each(pairingCases)(
    "maps $pairing.state exhaustively and hides entry choices",
    ({ pairing, kind }) => {
      const stage = deriveOnboardingStage(
        {
          kind: "ready",
          snapshot: uninitializedSnapshot(3, pairing),
        },
        { ...localEntry, entrySubstep: "import" },
      );

      expect(stage.kind).toBe(kind);
    },
  );

  it("cannot move backward after a stale snapshot result", () => {
    const store = createCanonicalStore();
    expect(
      store.getState().acceptSnapshot(readySnapshot(12, false, "starting")),
    ).toBe(true);
    expect(
      store.getState().acceptSnapshot(uninitializedSnapshot(11, null)),
    ).toBe(false);

    expect(
      deriveOnboardingStage(store.getState().loadState, localEntry),
    ).toEqual({
      kind: "product",
      accountId: "account-id",
    });
  });
});

function readySnapshot(
  revision: number,
  backupPending: boolean,
  networkState: AppSnapshot["backend"]["network"]["state"],
): AppSnapshot {
  return {
    revision,
    backend: {
      storeOpen: true,
      schemaVersion: 1,
      supportedSchemaVersion: 1,
      contentStorageDegraded: false,
      network: { state: networkState },
      },
    account: {
      state: "ready",
      accountId: "account-id",
      deviceId: "device-id",
      deviceGeneration: 1,
      profile: {
        displayName: "Deniz",
        about: null,
        status: null,
        hasAvatar: false,
        photoHash: null,
        banner: null, automated: false,
        revision: 1,
      },
      friendInvite: null,
      contacts: [],
      devices: { manifestId: "manifest-id", items: [] },
      isAdmin: true,
      backupPending,
    },
  };
}

function uninitializedSnapshot(
  revision: number,
  pairing: JoinerPairingSnapshot | null,
): AppSnapshot {
  const snapshot = readySnapshot(revision, false, "waiting_for_account");
  snapshot.account = { state: "uninitialized", pairing };
  return snapshot;
}
