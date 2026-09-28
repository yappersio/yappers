interface ImportMetaEnv {
  /**
   * `"1"` turns the UI latency trace on (MC3 instrumentation, `latencyTrace.ts`): set it for Vite
   * with `VITE_HUB_TRACE_LATENCY=1`; unset, every trace point is compiled out.
   */
  readonly VITE_HUB_TRACE_LATENCY?: string;
}
