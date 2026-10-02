import type { CurrentDeviceRevocation } from "../../bridge/deviceRevocationBridge";
import { matchesSessionIdentity } from "../../bridge/sessionBinding";
import type { DevicesProjection } from "./deviceModel";
/** A fresh exact-device proof can be newer than the canonical device list. This
 * readonly overlay never changes another device/generation or the saved snapshot. */
export function deviceRevocationProjection(projection: DevicesProjection | null, proof: CurrentDeviceRevocation | null) {
  const revoked = projection !== null && proof?.revoked === true && matchesSessionIdentity(proof, projection);
  return { revoked, projection: !revoked || projection === null ? projection : { ...projection, isAdmin: false,
    devices: projection.devices.map((device) => device.deviceId === projection.localDeviceId &&
      device.deviceGeneration === projection.localDeviceGeneration ? { ...device, status: "revoked" as const } : device) } };
}
