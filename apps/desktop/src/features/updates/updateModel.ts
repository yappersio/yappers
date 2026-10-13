export interface Release { version: string; notes: string; url?: string; sha256?: string }
export type UpdateError = "offline" | "signature" | "disk" | "configuration" | "changed" | "installer" | "invalid" | "unknown";

// SemVer comparison, including prereleases; build metadata never determines precedence.
const SEMVER = /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(?:-([\da-zA-Z-]+(?:\.[\da-zA-Z-]+)*))?(?:\+[\da-zA-Z-]+(?:\.[\da-zA-Z-]+)*)?$/;
function versionParts(value: string): { core: bigint[]; pre: string[] } {
  const match = SEMVER.exec(value);
  if (!match) throw new Error("update_invalid");
  const pre = match[4]?.split(".") ?? [];
  if (pre.some(p => /^\d+$/.test(p) && p.length > 1 && p.startsWith("0"))) throw new Error("update_invalid");
  return { core: match.slice(1, 4).map(BigInt), pre };
}
export function compareVersions(left: string, right: string): number {
  const a = versionParts(left), b = versionParts(right);
  for (let i = 0; i < 3; i++) if (a.core[i] !== b.core[i]) return a.core[i]! > b.core[i]! ? 1 : -1;
  if (!a.pre.length || !b.pre.length) return a.pre.length === b.pre.length ? 0 : a.pre.length ? -1 : 1;
  for (let i = 0; i < Math.max(a.pre.length, b.pre.length); i++) {
    const x = a.pre[i], y = b.pre[i];
    if (x === y) continue;
    if (x === undefined || y === undefined) return x === undefined ? -1 : 1;
    const xn = /^\d+$/.test(x), yn = /^\d+$/.test(y);
    if (xn && yn) return BigInt(x) > BigInt(y) ? 1 : -1;
    if (xn !== yn) return xn ? -1 : 1;
    return x > y ? 1 : -1;
  }
  return 0;
}
export function parseAndroidRelease(value: unknown, insecure = false): Release | null {
  if (typeof value !== "object" || value === null || Array.isArray(value)) throw new Error("update_invalid");
  const android = (value as Record<string, unknown>).android;
  if (android === undefined) return null;
  if (typeof android !== "object" || android === null || Array.isArray(android)) throw new Error("update_invalid");
  const { version, url, sha256, notes } = android as Record<string, unknown>;
  if (typeof version !== "string" || typeof url !== "string" || typeof sha256 !== "string" || !/^[a-fA-F0-9]{64}$/.test(sha256) || typeof notes !== "string" || notes.length > 32_768) throw new Error("update_invalid");
  versionParts(version);
  const parsed = new URL(url);
  if (parsed.protocol !== "https:" && !(insecure && parsed.protocol === "http:" && ["127.0.0.1", "localhost", "10.0.2.2"].includes(parsed.hostname))) throw new Error("update_invalid");
  if (parsed.username || parsed.password) throw new Error("update_invalid");
  return { version, url, sha256: sha256.toLowerCase(), notes };
}
export function updateError(error: unknown): UpdateError {
  const message = String(error).toLowerCase();
  if (/signature|public.key|minisign|checksum|sha256/.test(message)) return "signature";
  if (/disk|space|permission denied|access.*denied|os error (5|28|112)|update_disk/.test(message)) return "disk";
  if (/network|connect|dns|timed? ?out|timeout|offline|http status|error sending request/.test(message)) return "offline";
  if (/configuration/.test(message)) return "configuration";
  if (/changed/.test(message)) return "changed";
  if (/installer|install_permission/.test(message)) return "installer";
  if (/invalid|deserialize|json/.test(message)) return "invalid";
  return "unknown";
}
