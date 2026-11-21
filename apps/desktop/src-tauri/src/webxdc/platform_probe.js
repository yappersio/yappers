// The platform smoke (note 33, S0b/S2): drive the product runner from the
// main page when the native child view has no debugger endpoint. It creates an
// account in a fresh data directory, opens the hostile fixture against a
// loopback sink twice (the second run proves the encrypted storage survives a
// close), stores one update from the instance's peer each time and lets the
// product delivery pass hand it to the app, reads the live probe state back,
// closes the view and writes one JSON report for `webxdc-probe.mjs`.
//
// Opening a new account slot reloads the main page, so the phase and the
// completed runs live in localStorage and every document resumes where the
// previous one stopped. The native app view itself lives in the Rust runner,
// so it survives a main-page reload.
//
// The runner compiles this file only into an unsigned runtime-e2e build, and
// only when HUB_WEBXDC_E2E_PROBE_ORIGIN and HUB_WEBXDC_E2E_PROBE_REPORT are set.

(function () {
  "use strict";

  const origin = __PROBE_ORIGIN__;
  const reportPath = __PROBE_REPORT__;
  const token = __PROBE_TOKEN__;
  const runId = `${Date.now()}-${Math.random().toString(36).slice(2)}`;
  const STORE_KEY = `__yappers_webxdc_platform_probe_v1__:${token}`;
  // Tauri's init scripts also reach subframes on WebView2; only the top
  // document may drive the one product view.
  if (window.top !== window) return;
  if (window.__YAPPERS_WEBXDC_PLATFORM_PROBE__) return;
  window.__YAPPERS_WEBXDC_PLATFORM_PROBE__ = true;

  const delay = (milliseconds) =>
    new Promise((resolve) => setTimeout(resolve, milliseconds));

  function describe(error) {
    return String((error && (error.stack || error.message)) || error);
  }

  function invoke(command, args) {
    return window.__TAURI_INTERNALS__.invoke(command, args);
  }

  function loadState() {
    try {
      const raw = localStorage.getItem(STORE_KEY);
      const parsed = raw ? JSON.parse(raw) : null;
      if (
        parsed &&
        typeof parsed.phase === "string" &&
        Array.isArray(parsed.runs)
      ) {
        return parsed;
      }
    } catch {
      // A blocked store starts the probe over.
    }
    return { phase: "start", platform: null, runs: [] };
  }

  function storeState(state) {
    try {
      localStorage.setItem(STORE_KEY, JSON.stringify(state));
    } catch {
      // The in-memory run continues; only reload recovery is lost.
    }
  }

  async function waitFor(check, timeoutMs, label) {
    const deadline = Date.now() + timeoutMs;
    while (Date.now() < deadline) {
      try {
        if (await check()) return;
      } catch {
        // Startup replaces the document context; keep polling.
      }
      await delay(250);
    }
    throw new Error(label);
  }

  async function snapshot() {
    try {
      const value = await invoke("webxdc_e2e_probe_snapshot");
      if (!value) return null;
      // wry returns the evaluated string JSON-encoded once; some engines hand
      // back the object directly, so accept both shapes.
      const first = JSON.parse(value);
      return typeof first === "string" ? JSON.parse(first) : first;
    } catch {
      return null;
    }
  }

  function reportJson(state) {
    return JSON.stringify({
      ...state,
      origin,
      reportPath,
      runId,
      stage: state.phase,
      href: location.href,
    });
  }

  async function saveReport(state) {
    state.seq = (state.seq ?? 0) + 1;
    try {
      await invoke("webxdc_e2e_write_report", { json: reportJson(state) });
    } catch {
      // The final write below is the one the harness must see.
    }
  }

  async function persist(state) {
    storeState(state);
    await saveReport(state);
  }

  async function ensureAccount(state) {
    // Let the normal onboarding screen settle before touching the account
    // registry, so the two do not race for the empty slot.
    await new Promise((resolve) => {
      if (document.readyState === "complete") return resolve();
      window.addEventListener("load", resolve, { once: true });
    });
    await delay(3_000);
    if (state.phase === "start") {
      const listed = await invoke("accounts_list");
      if (listed.accounts.some((account) => account.state === "ready")) {
        state.phase = "account";
        await persist(state);
      } else {
        // The fresh start opens one onboarding slot; this is the same add the
        // onboarding UI performs, and the page reloads into it.
        state.phase = "adding";
        await persist(state);
        await invoke("accounts_add").catch(() => {});
        state.phase = "account";
        await persist(state);
      }
    }
    if (state.phase === "adding") {
      state.phase = "account";
      await persist(state);
    }
    await waitFor(
      async () => {
        const binding = await invoke("accounts_bind_ui");
        return typeof binding?.slot === "string" && binding.slot !== "";
      },
      120_000,
      "the account slot did not open",
    );
    await waitFor(
      () => typeof window.__TAURI_INTERNALS__?.invoke === "function",
      60_000,
      "the main page did not come back after the account swap",
    );
    for (let attempt = 0; attempt < 120; attempt += 1) {
      try {
        // The response carries the recovery phrase; this script must never
        // store or report it, and nothing here reads it.
        await invoke("create_account", { password: null });
        return;
      } catch (error) {
        if (error?.code === "account_exists") return;
        await delay(500);
      }
    }
    throw new Error("the account was not created");
  }

  async function driveRun(state, number) {
    const index = number - 1;
    state.phase = `run${number}`;
    await persist(state);
    const existing = state.runs[index];
    if (existing?.closed) return;
    const status = await invoke("webxdc_status");
    let opened = existing?.opened ?? null;
    // The native window count before the app opens; a popup the engine
    // creates without reaching the runner's handler would raise it.
    let windowsBefore = existing?.nativeWindows?.before ?? null;
    if (!status.open) {
      windowsBefore = await invoke("webxdc_e2e_native_windows");
      opened = await invoke("webxdc_e2e_open_hostile", {
        request: {
          x: 40,
          y: 40,
          width: 800,
          height: 600,
          probe: origin,
          instance: "platform-probe",
        },
      });
    } else if (!opened) {
      opened = status;
    }
    if (!existing) {
      state.runs[index] = {
        opened,
        probe: null,
        updates: null,
        status: null,
        proxyProbe: null,
        incomingSent: false,
        nativeWindows: { before: windowsBefore, after: null },
        closed: null,
      };
      await persist(state);
    }
    const current = state.runs[index];
    await waitFor(
      async () => {
        const found = await snapshot();
        return found?.listenerReady === true || found?.done === true;
      },
      60_000,
      "the app did not register its update listener",
    );
    // An incoming update from the instance's peer, stored and delivered by the
    // product path; the app's listener must receive it with the peer's sender.
    if (!current.incomingSent) {
      await invoke("webxdc_e2e_deliver_update", {
        payload: JSON.stringify({ probe: "incoming", run: number }),
        sequence: number,
      });
      current.incomingSent = true;
      await persist(state);
    }
    await waitFor(
      async () => (await snapshot())?.done === true,
      180_000,
      "the app did not finish its probe",
    );
    // The page marks itself done before its last two refusal attempts (frame
    // and SVG navigation) fire; let those reach the navigation handler.
    await delay(1_500);
    current.probe = await snapshot();
    current.updates = await invoke("webxdc_e2e_updates");
    current.status = await invoke("webxdc_status");
    // The Android view has no proxy trap: its host filter is the block there.
    current.proxyProbe =
      current.status.proxyPort == null ? null : await invoke("webxdc_e2e_probe_proxy");
    current.nativeWindows = {
      before: current.nativeWindows?.before ?? null,
      after: await invoke("webxdc_e2e_native_windows"),
    };
    current.closed = await invoke("webxdc_close");
    await persist(state);
  }

  async function run() {
    const state = loadState();
    // If one invoke never settles, still leave a report that names the phase.
    // Once the run has finished, a late watchdog must not replace that report.
    const watchdog = setTimeout(() => {
      if (state.phase === "finished") return;
      state.error = state.error ?? `the platform probe timed out at ${state.phase}`;
      saveReport(state);
    }, 240_000);
    try {
      await waitFor(
        () => typeof window.__TAURI_INTERNALS__?.invoke === "function",
        60_000,
        "the main page did not expose the Tauri invoke bridge",
      );
      await saveReport(state);
      if (state.phase === "finished") return;
      if (!state.platform) {
        state.platform = await invoke("webxdc_platform_status");
        await persist(state);
        if (!state.platform.available) {
          state.phase = "finished";
          await persist(state);
          return;
        }
      }
      if (state.phase === "start" || state.phase === "adding" || state.phase === "account") {
        await ensureAccount(state);
        state.phase = "run1";
        await persist(state);
      }
      if (state.phase === "run1") {
        await driveRun(state, 1);
        state.phase = "run2";
        await persist(state);
      }
      if (state.phase === "run2") {
        await driveRun(state, 2);
        state.phase = "finished";
        await persist(state);
      }
    } catch (error) {
      state.error = describe(error);
      try {
        state.status = await invoke("webxdc_status");
        state.closed = await invoke("webxdc_close");
      } catch {
        // The report below still names the first failure.
      }
      await saveReport(state);
    } finally {
      clearTimeout(watchdog);
      if (state.phase !== "finished" && state.error === undefined) {
        state.error = `the platform probe stopped at ${state.phase}`;
      }
      try {
        state.seq = (state.seq ?? 0) + 1;
        await invoke("webxdc_e2e_write_report", { json: reportJson(state) });
      } finally {
        // The probe state is not needed after the final report; drop it so a
        // reused main profile keeps no part of the run.
        try {
          localStorage.removeItem(STORE_KEY);
        } catch {
          // A blocked store holds nothing this probe wrote.
        }
      }
    }
  }

  run().catch((error) => {
    // The harness times out and prints the app's stderr when the report cannot
    // be written at all; nothing here may throw into the host page.
    console.error("webxdc platform probe:", describe(error));
  });
})();
