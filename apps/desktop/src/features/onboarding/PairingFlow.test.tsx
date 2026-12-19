import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import type { JoinerPairingSnapshot } from "../../bridge/backend";
import { I18nProvider } from "../../i18n/I18nProvider";
import { PairingFlow } from "./PairingFlow";

function render(pairing: JoinerPairingSnapshot, pending = false): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference="en" systemLanguages={["en"]}>
      <PairingFlow
        pairing={pairing}
        pending={pending}
        error={null}
        deviceName="CANER-PC"
        onDeviceNameChange={() => {}}
        onCancel={() => {}}
        onRetry={() => {}}
        onResume={() => {}}
        onAnswerWords={() => {}}
        onStartFromCode={() => {}}
      />
    </I18nProvider>,
  );
}

function buttons(html: string): string[] {
  return html.match(/<button[^>]*>/g) ?? [];
}

describe("interrupted pairing", () => {
  for (const discard_started of [false, true]) {
    it(`offers discard and log export with prior cleanup ${discard_started}`, () => {
      const html = render({ session_id: "orphan", state: "discard_required", discard_started, reason: "interrupted" });
      expect(buttons(html)).toHaveLength(2);
      expect(html).toContain('data-variant="danger"');
      expect(html).toContain(discard_started ? "Retry cleanup" : "Discard pairing");
      expect(html).toContain("Pairing was interrupted");
      expect(html).not.toContain("Diagnostic code: interrupted");
      expect(html).not.toContain('data-scope="pairing-motif"');
      expect(html).not.toContain("Resume");
    });
  }

  it("explains unconfirmed approval and offers an explicit return to setup", () => {
    const html = render({ session_id: "s", state: "recovery", history_unavailable: false, bootstrap_pending: true, reason: "source_unavailable" });
    expect(buttons(html)).toHaveLength(3);
    expect(html).toContain("has not received the approval");
    expect(html).toContain("Return to setup");
    expect(html).toContain("Resume");
    expect(html).not.toContain("The sync can pick up");
  });

  it("keeps Cancel busy while cancelling, with the shared status stage", () => {
    const html = render({ session_id: "orphan", state: "cancelling" });
    const all = buttons(html);
    expect(all).toHaveLength(2);
    expect(all[0]).not.toContain("disabled");
    expect(all[1]).toContain('aria-busy="true"');
    expect(html).toContain("Cancelling pairing");
    expect(html).toMatch(/data-scope="status" data-part="stage" data-state="running"/);
  });

  it("offers Resume without a destructive cancel after installation", () => {
    const html = render({ session_id: "s", state: "recovery", history_unavailable: true, bootstrap_pending: false, reason: "interrupted" });
    expect(buttons(html)).toHaveLength(3);
    expect(html).toContain("Return to setup");
    expect(html).toContain("Resume");
    expect(html).not.toContain(">Cancel<");
    expect(html).toContain("Bring one of your other devices online");
  });
});

describe("pairing progress", () => {
  it("keeps Save logs available during a stalled join or retry", () => {
    for (const state of ["connecting", "catching_up", "installing", "cancelling"] as const) {
      expect(render({ state, session_id: "s" }, true)).toContain("Save logs");
    }
    expect(render({ state: "recovery", session_id: "s", bootstrap_pending: false,
      history_unavailable: false, reason: "source_unavailable" })).toContain("Save logs");
  });

  it("distinguishes a received approval from a new pairing after a lost connection", () => {
    const html = render({ session_id: "s", state: "recovery", history_unavailable: false, bootstrap_pending: false, reason: "source_unavailable" });
    expect(html).toContain("Approval received");
    expect(html).toContain("Resume");
    expect(html).toContain("Return to setup");
    expect(html).not.toContain(">Cancel<");
  });

  it("shows the reported removal and a way back when a device was withdrawn", () => {
    const html = render({ session_id: "s", state: "recovery", history_unavailable: true, bootstrap_pending: false, reason: "withdrawn" } as JoinerPairingSnapshot);
    expect(html).toContain("Pairing approval withdrawn");
    expect(html).toContain("Return to setup");
    expect(html).not.toContain("Approval received");
    expect(html).toContain("Save logs");
  });

  it("shows the reverse join connecting before the words", () => {
    const html = render({ session_id: "s", state: "connecting" });
    expect(html).toContain("Reaching your other device");
    expect(html).toContain('aria-label="Back"');
    expect(buttons(html)).toHaveLength(3);
  });

  it("plays the shared status animation with Pause while catching up", () => {
    const html = render({ session_id: "s", state: "catching_up" });
    expect(html).toMatch(/data-scope="status" data-part="stage" data-state="running"/);
    expect(html).toContain("Catching up with your device");
    expect(html).toContain("Pause sync");
    expect(buttons(html)).toHaveLength(2);
  });

  it("shows the code, its countdown and a copy action while waiting", () => {
    const html = render({
      session_id: "s",
      state: "waiting",
      replaced_previous_session: false, pairing_code: "hubpair:ybndrfg8ejkm", short_code: "4XH2K-9MQ7R",
      expires_at_ms: Date.now() + 4 * 60_000 + 32_000,
    });
    expect(html).toContain('role="img" aria-label="Device pairing QR code"');
    expect(html).toMatch(/Expires in 4:3\d/);
    expect(html).toContain('data-scope="copy-field"');
    // UX-2: the short code leads; the long code waits behind its disclosure.
    expect(html).toContain("4XH2K-9MQ7R");
    expect(html).toContain("Show the long code");
    expect(html).toContain('aria-label="Back"');
    expect(html).toContain("Save logs");
  });

  it("says an expired code expired and offers no copy", () => {
    const html = render({
      session_id: "s",
      state: "waiting",
      replaced_previous_session: false, pairing_code: "hubpair:ybndrfg8ejkm", short_code: "4XH2K-9MQ7R",
      expires_at_ms: Date.now() - 1_000,
    });
    expect(html).toContain("This code expired");
    expect(html).not.toContain('data-scope="copy-field"');
    expect(html).not.toContain('data-scope="qr-frame"');
  });
});
