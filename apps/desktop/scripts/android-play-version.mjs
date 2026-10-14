/** The Android encoding used by Tauri; disallow components that would collide. */
export function androidVersion(version, previousCode = 0) {
  if (!/^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)$/.test(version))
    throw Error('Play releases require a stable major.minor.patch app version');
  const [major, minor, patch] = version.split('.').map(Number);
  const code = major * 1_000_000 + minor * 1_000 + patch;
  if (minor >= 1000 || patch >= 1000 || !Number.isSafeInteger(code) || code < 1 || code > 2_100_000_000)
    throw Error('App version cannot be encoded as a unique Play versionCode');
  if (!Number.isSafeInteger(previousCode) || previousCode < 0 || code <= previousCode)
    throw Error('Bump the app version above the highest versionCode already uploaded to Play');
  return { name: version, code };
}
