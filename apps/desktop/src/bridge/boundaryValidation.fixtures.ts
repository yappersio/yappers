import type { AppSnapshot, PacketDeliveryResponse, FriendControlResponse } from "./backend";

export const snapshotFixture: AppSnapshot = {
  revision: 7,
  backend: { storeOpen: true, schemaVersion: 1, supportedSchemaVersion: 1,
    contentStorageDegraded: false, network: { state: "waiting_for_account" } },
  account: { state: "ready", accountId: "a".repeat(64), deviceId: "b".repeat(64), deviceGeneration: 1,
    profile: null, friendInvite: null, contacts: [], devices: { manifestId: "c".repeat(64), items: [] },
    isAdmin: true, backupPending: true, pairingApproval: null, pairingInvitation: null },
};
export const packetFixture: PacketDeliveryResponse = {
  revision: 7, snapshot: null, accountId: "a".repeat(64), peerAccountId: "b".repeat(64),
  deliveryId: "c".repeat(32), packetId: "d".repeat(64), deliveryPath: "deferred",
  receiptVerified: false, outboxPending: true, deliveryStateDegraded: false, snapshotRefreshFailed: false,
};
export const friendFixture: FriendControlResponse = {
  snapshot: snapshotFixture, requestId: "a".repeat(32), deliveryId: "b".repeat(32), packetId: "c".repeat(64),
  deliveryPath: "deferred", receiptVerified: false, outboxPending: true,
  localFriendInvitePrepared: false, deliveryStateDegraded: false, networkRefreshFailed: false,
};
