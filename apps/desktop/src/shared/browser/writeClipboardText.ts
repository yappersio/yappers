/** Start the clipboard operation in the click, even when its text needs an async read. */
export function writeClipboardText(
  text: string | (() => Promise<string | null>),
): Promise<boolean> {
  if (typeof text === "string") {
    return navigator.clipboard.writeText(text).then(() => true);
  }

  const value = text();
  if (typeof ClipboardItem !== "undefined" && typeof navigator.clipboard.write === "function") {
    let cancelled = false;
    const data = value.then((next) => {
      if (next === null) {
        cancelled = true;
        throw new Error("clipboard text cancelled");
      }
      return new Blob([next], { type: "text/plain" });
    });
    // A permission failure may reject write before the browser consumes the deferred data.
    void data.catch(() => undefined);
    return navigator.clipboard.write([new ClipboardItem({ "text/plain": data })]).then(
      () => true,
      (error: unknown) => {
        if (cancelled) return false;
        throw error;
      },
    );
  }

  return value.then(async (next) => {
    if (next === null) return false;
    await navigator.clipboard.writeText(next);
    return true;
  });
}
