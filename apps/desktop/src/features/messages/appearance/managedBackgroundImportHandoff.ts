export async function settleManagedBackgroundImport({
  requestGeneration,
  currentGeneration,
  ownsSession,
  commit,
  release,
  onUncommitted,
}: {
  requestGeneration: number;
  currentGeneration(): number;
  ownsSession(): boolean;
  commit(): Promise<boolean>;
  release(): Promise<unknown>;
  onUncommitted(): void;
}): Promise<void> {
  try {
    const committed = await commit();
    if (
      requestGeneration !== currentGeneration() ||
      !ownsSession()
    ) {
      return;
    }
    if (!committed) onUncommitted();
  } finally {
    await release();
  }
}
