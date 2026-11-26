export type AppRouteDescriptor =
  | { kind: "devices" }
  | { kind: "activity" };

export type AppOpenIntent =
  | { kind: "navigate"; route: AppRouteDescriptor }
  | { kind: "add-friend"; invite: string }
  | { kind: "open-person"; accountId: string }
  | { kind: "open-message"; accountId: string }
  | { kind: "join-space"; link: string }
  /**
   * `yappers://yapps/add?src=`: add a Yapp to My Yapps after the person confirms. `src` is as the
   * link carried it; the sheet refuses one that is not a yappers.io Yapp source (`yappLink.ts`).
   */
  | { kind: "add-yapp"; src: string };

export type OpenIntentParseError =
  | "url-too-long"
  | "invalid-scheme"
  | "invalid-url"
  | "invalid-authority"
  | "invalid-encoding"
  | "invalid-path"
  | "invalid-query"
  | "invalid-id"
  | "unsupported-destination";

export type OpenIntentRejection =
  | OpenIntentParseError
  | "account-not-ready"
  | "target-unavailable"
  | "queue-overflow"
  | "open-intent-unavailable";

export type ParseOpenIntentResult =
  | { ok: true; intent: AppOpenIntent }
  | { ok: false; error: OpenIntentParseError };
