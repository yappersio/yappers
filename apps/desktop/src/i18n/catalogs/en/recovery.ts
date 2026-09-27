// Startup and account recovery (design-system 10.14).
export const recoveryMessages = {
  startupSchemaTitle: "This version can\u2019t open your data",
  startupStoreTitle: "Local data could not be read",
  startupBackendTitle: "Hub\u2019s service is not responding",
  accountRequired: "This device needs recovery",
  accountDetail: "Hub cannot authorize normal account actions from this device\u2019s current state.",
  normalActionsBlocked:
    "Messages, Spaces and device changes stay unavailable until the account reports ready.",
  refresh: "Refresh",
  refreshFailed: "The account state could not be refreshed.",
} as const;
