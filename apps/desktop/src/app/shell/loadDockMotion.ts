/** The shell's lazy leaf: one module request, shared by every caller. */
let loading: Promise<typeof import("./contextDockMotion")> | null = null;

export function loadContextDockMotion(): Promise<typeof import("./contextDockMotion")> {
  if (loading === null) {
    loading = import("./contextDockMotion");
    void loading.catch(() => { loading = null; });
  }
  return loading;
}
