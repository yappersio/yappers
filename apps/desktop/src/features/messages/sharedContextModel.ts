// Where the shared-content panel stands in the context column (pure): it is open only while the
// column shows it, so the header toggle reads pressed then alone, and a column closed under it
// (the overlay sheet's own close, a hidden docked column, a suspension) returns it to the profile.

export interface SharedColumnState {
  /** The route's context view is the shared-content panel. */
  shared: boolean;
  /** The context column is on screen now (`useContextColumn().shown`). */
  columnShown: boolean;
}

/** The toggle's pressed state; once false while `shared` holds, the route returns to the profile. */
export function sharedPanelOpen(state: SharedColumnState): boolean {
  return state.shared && state.columnShown;
}

/** The header toggle and Ctrl+Shift+F: back to the profile when shown, else open and show it. */
export function toggleSharedPanel(state: SharedColumnState): { shared: boolean; reveal: boolean } {
  return sharedPanelOpen(state) ? { shared: false, reveal: false } : { shared: true, reveal: true };
}
