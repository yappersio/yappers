// The dock's add tile (decision 2026-11-26): with Spaces in the dock, Create and Join are one
// quiet "+" slot that opens the Add a Space dialog; with none, the dock keeps the two whole
// New and Join items it always showed. Pure so the shell's behaviour is testable without a DOM.

export type AddSpaceChoice = "create" | "join";

/** The items a switcher draws: one add tile beside Spaces, both whole items in an empty dock. */
export function addSpaceDockItems<T extends { kind: string }>(
  items: readonly T[],
  hasSpaces: boolean,
): T[] {
  return hasSpaces ? items.filter((item) => item.kind !== "join") : [...items];
}

/** Whether pressing this switcher item opens the Add a Space dialog instead of the old flow. */
export function opensAddSpaceDialog(kind: string, hasSpaces: boolean): boolean {
  return hasSpaces && (kind === "create" || kind === "join");
}

/** The two existing flows, as the dialog's cards name them. */
export interface AddSpaceHandlers {
  create(): void;
  join(): void;
}

/** Run the flow the chosen card names: New Space creates, Join a Space joins. */
export function runAddSpaceChoice(choice: AddSpaceChoice, handlers: AddSpaceHandlers): void {
  handlers[choice]();
}

/** The dialog's Escape contract, so a static test can state it beside the rendered buttons. */
export function addSpaceDialogDismisses(key: string): boolean {
  return key === "Escape";
}
