// Device-local preference shared by the connection cards and push preview.
export function connectionPrivacyHandlers(context) {
  let choice = ["push-privacy", "screen-share-privacy", "space-relays-privacy", "space-relays-changed", "gifs-privacy"].includes(context.world.scenario) ? "private" : "standard";
  let configured = context.world.scenario !== "onboarding";
  let previewChoice = null;
  const snapshot = () => ({ connectionPrivacy: choice, configured, readFailed: false, applies: true, linkPreviewsDefault: choice === "standard" });
  const previews = () => {
    const value = previewChoice ?? choice === "standard";
    return { previews: value, choice: previewChoice, allowed: value && choice === "standard" };
  };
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
      link_previews_get: previews,
      link_previews_set(args) {
        if (typeof args.enabled !== "boolean") throw { code: "link_previews_unavailable" };
        previewChoice = args.enabled;
        return previews();
      },
    },
  };
}
