/** Local browser cleanup cannot prevent the native recovery path from restarting. */
export function restartWithInboxCleanup(
  restart: () => Promise<void>,
  discard: () => Promise<void>,
): Promise<void> {
  void Promise.resolve()
    .then(discard)
    .catch(() => {});
  return restart();
}
