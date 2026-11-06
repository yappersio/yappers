// Device-local preference shared by the connection cards and push preview.
export function connectionPrivacyHandlers(context) {
  let choice = ["push-privacy", "screen-share-privacy", "space-relays-privacy", "space-relays-changed"].includes(context.world.scenario) ? "private" : "standard";
  let configured = context.world.scenario !== "onboarding";
  const snapshot = () => ({ connectionPrivacy: choice, configured, readFailed: false, applies: true, linkPreviewsDefault: choice === "standard" });
  return {
    isPrivate: () => choice === "private",
    commands: {
      connection_privacy_get: snapshot,
      connection_privacy_set(args) {
        if (!["standard", "private"].includes(args.choice)) throw { code: "connection_privacy_unavailable" };
        choice = args.choice;
        configured = true;
        return snapshot();
      },
    },
  };
}
