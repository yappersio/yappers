export interface SessionIdentity { accountId: string; localDeviceId: string; localDeviceGeneration: number }
export const sessionIdentityKey = (identity: SessionIdentity) =>
  `${identity.accountId}:${identity.localDeviceId}:${identity.localDeviceGeneration}`;
