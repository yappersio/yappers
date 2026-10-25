/** A tool result is only "shown" after its real conversation has opened/focused. */
export async function showToolSource<Result extends string>(options: {
  load(): Promise<Result>;
  success: Result;
  isCurrent(): boolean;
  open(): boolean | void;
  reveal?(): void;
}): Promise<Result | "stale" | "failed"> {
  if (!options.isCurrent()) return "stale";
  const result = await options.load();
  if (!options.isCurrent()) return "stale";
  if (result !== options.success) return result;
  if (options.open() === false) return "failed";
  // Opening may intentionally park/unmount the tool; its earlier generation must not
  // cancel the successful handoff. The open callback itself owns account/workspace guards.
  options.reveal?.();
  return result;
}
