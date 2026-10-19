// The unsupported native-plugin boundary, with the existing privacy-mode world.
export function pushSettingsHandlers(context, isPrivate) {
  let explicit = null, revision = 0;
  const snapshot = () => ({ enabled: explicit ?? !isPrivate(), explicit,
    defaultReason: isPrivate() ? "privacy" : "none", state: "unsupported",
    reason: "no native push", attempts: null, revision });
  return {
    push_settings_get: snapshot,
    push_settings_set({ enabled }) {
      if (typeof enabled !== "boolean") throw { code: "invalid_push_token" };
      explicit = enabled; revision += 1;
      const result = snapshot();
      context.emit("push-settings-changed", result);
      return result;
    },
  };
}
