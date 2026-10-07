/** Warming the menu and opening its picker share the same module request. */
let loading: Promise<typeof import("./BuildingPicker")> | null = null;

export function loadPixelBuildingPicker(): Promise<typeof import("./BuildingPicker")> {
  if (loading === null) {
    loading = import("./BuildingPicker");
    void loading.catch(() => { loading = null; });
  }
  return loading;
}
