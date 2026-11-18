import type { ReactNode } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { beforeEach, describe, expect, it } from "vitest";

import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole, hasPart, isPressed, parseMarkup, textContent } from "../../test/markup";
import { appLockPhaseOf, appLockStore } from "./appLockStore";
import { LockCallsView, type LockCallsViewProps } from "./LockCalls";
import { LockClockView } from "./LockClock";
import { LockPromptView, type LockPromptViewProps } from "./LockPrompt";
import { LockBoundary, LockScreen } from "./LockScreen";

type Locale = "en" | "tr";

function render(node: ReactNode, locale: Locale = "en"): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      {node}
    </I18nProvider>,
  );
}

const NOON = Date.UTC(2026, 6, 15, 12, 0, 0);

function prompt(overrides: Partial<LockPromptViewProps> = {}, locale: Locale = "en"): string {
  return render(
    <LockPromptView
      kind="locked"
      account={{ accountId: "a".repeat(64), name: "Deniz" }}
      password=""
      onPasswordChange={() => undefined}
      onSubmit={() => undefined}
      pending={false}
      notice={null}
      announcement={{ text: "", id: 0 }}
      capsLock={false}
      onCapsLock={() => undefined}
      clock={<LockClockView now={NOON} localeTag={locale === "en" ? "en-US" : "tr-TR"} />}
      {...overrides}
    />,
    locale,
  );
}

function submitButton(html: string) {
  return byRole(html, "button", "Unlock") ?? byRole(html, "button", "Kilidi a\u00e7");
}

describe("the lock screen's card", () => {
  it("names the screen for assistive technology, shows the clock at its head, the account's name, and a password field", () => {
    const html = prompt();
    expect(html).toContain("Yappers is locked");
    expect(html).toContain("hub-visually-hidden");
    expect(html).not.toContain("It keeps running in the background.");
    expect(html).toContain("Deniz");
    expect(hasPart(html, "avatar", "root")).toBe(true);
    const time = /<time[^>]*dateTime="([^"]*)"|<time[^>]*datetime="([^"]*)"/u.exec(html);
    expect(time?.[1] ?? time?.[2]).toBe(new Date(NOON).toISOString());
    expect(html).toMatch(/type="password"/u);
    expect(html).toContain("Password");
    expect(html).toContain("Show password");
    const button = submitButton(html);
    expect(button?.attrs["aria-disabled"]).toBeUndefined();
    expect(button?.attrs.type).toBe("submit");
  });

  it("puts the quiet living indicators under the identity (#171)", () => {
    const html = prompt({ ambient: <div data-part="ambient">Mirroring 2 Spaces</div> });
    expect(html).toContain("Mirroring 2 Spaces");
    expect(html.indexOf("Mirroring 2 Spaces")).toBeGreaterThan(html.indexOf("Deniz"));
    expect(html.indexOf("Mirroring 2 Spaces")).toBeLessThan(html.indexOf("Password"));
  });

  it("shows no name or avatar when the account is not known, only a mark", () => {
    const html = prompt({ account: null });
    expect(html).toContain("Your account");
    expect(html).not.toContain("Deniz");
    expect(hasPart(html, "avatar", "root")).toBe(false);
    expect(hasPart(html, "lock", "mark")).toBe(true);
  });

  it("is the startup prompt when Yappers just started: nothing connects until the password", () => {
    const html = prompt({ kind: "sealed" });
    expect(html).toContain("Welcome back");
    expect(html).not.toContain("Nothing connects until you do.");
    expect(html).not.toContain("It keeps running in the background.");
  });

  it("shows a refusal under the field and counts its wait", () => {
    const html = prompt({
      notice: { text: "That password is not right. Try again in 12 seconds.", waitMs: 12_000, tone: "error" },
    });
    expect(html).toContain("That password is not right. Try again in 12 seconds.");
    expect(html).toMatch(/data-invalid/u);
    // Nothing is sent while the wait runs: the button waits with it.
    expect(submitButton(html)?.attrs["aria-disabled"]).toBe("true");
  });

  it("lets the person try again once the wait is over, the refusal still named", () => {
    const html = prompt({
      notice: { text: "That password is not right.", waitMs: 0, tone: "error" },
    });
    expect(html).toContain("That password is not right.");
    expect(submitButton(html)?.attrs["aria-disabled"]).toBeUndefined();
  });

  it("shows a wait a restart left running before any entry", () => {
    const html = prompt({
      kind: "sealed",
      notice: { text: "Too many wrong passwords. Try again in 1 minute.", waitMs: 60_000, tone: "wait" },
    });
    expect(html).toContain("Too many wrong passwords. Try again in 1 minute.");
    expect(submitButton(html)?.attrs["aria-disabled"]).toBe("true");
  });

  it("looks busy while an entry is out, and takes no second press", () => {
    const button = submitButton(prompt({ pending: true }));
    expect(button?.attrs["aria-busy"]).toBe("true");
    expect(button?.attrs["aria-disabled"]).toBe("true");
  });

  it("says a paste over 1,024 bytes is too long, and sends nothing", () => {
    const html = prompt({ password: "x".repeat(1025) });
    expect(html).toContain("That password is too long.");
    expect(submitButton(html)?.attrs["aria-disabled"]).toBe("true");
    const fine = prompt({ password: "x".repeat(1024) });
    expect(fine).not.toContain("too long");
    expect(submitButton(fine)?.attrs["aria-disabled"]).toBeUndefined();
  });

  it("answers Unlock with an empty field itself, never with a silent nothing", () => {
    // The button stays pressable with an empty field: the entry answers "Enter a password."
    expect(submitButton(prompt({ password: "" }))?.attrs["aria-disabled"]).toBeUndefined();
  });

  it("shows Caps Lock when it is on, in a line whose room is always kept", () => {
    const on = prompt({ capsLock: true });
    expect(on).toMatch(/data-part="caps" data-state="on"/u);
    expect(on).toContain("Caps Lock is on");
    const off = prompt({ capsLock: false });
    expect(off).toMatch(/data-part="caps" data-state="off"/u);
    expect(off).not.toContain("Caps Lock is on");
  });

  it("announces a refusal once through its own live region", () => {
    const html = prompt({ announcement: { text: "That password is not right.", id: 3 } });
    const region = parseMarkup(html);
    expect(textContent(region)).toContain("That password is not right.");
    expect(html).toMatch(/data-part="announce"/u);
    expect(html).toMatch(/role="status"/u);
  });

  it("speaks Turkish, with none of the English left", () => {
    const html = prompt({}, "tr");
    expect(html).toContain("Yappers kilitli");
    expect(html).toContain("Kilidi a\u00e7");
    expect(html).toContain("Parola");
    expect(html).not.toContain("Password");
    expect(html).not.toContain("Unlock");
    const sealed = prompt({ kind: "sealed" }, "tr");
    expect(sealed).toContain("Tekrar ho\u015f geldin");
  });
});

describe("the calls a locked app shows", () => {
  function calls(overrides: Partial<LockCallsViewProps> = {}, locale: Locale = "en"): string {
    return render(
      <LockCallsView
        calls={{ ring: null, held: null }}
        answering={false}
        ended={false}
        onAccept={() => undefined}
        onDecline={() => undefined}
        onMute={() => undefined}
        onHangUp={() => undefined}
        {...overrides}
      />,
      locale,
    );
  }

  it("shows nothing when there is no call", () => {
    expect(calls()).toBe("");
  });

  it("rings as Incoming call, with Decline and Accept, and never says who", () => {
    const html = calls({ calls: { ring: { callId: "call-1", video: false }, held: null } });
    expect(byRole(html, "region", "Incoming call")).not.toBeNull();
    expect(byRole(html, "button", "Accept")).not.toBeNull();
    expect(byRole(html, "button", "Decline")).not.toBeNull();
    expect(html).not.toContain("Deniz");
    expect(hasPart(html, "avatar", "root")).toBe(false);
    // The ring is announced when it arrives.
    expect(byRole(html, "alert", "Incoming call")).not.toBeNull();
    expect(html).not.toContain("Enter your password to answer.");
  });

  it("asks for the password once Accept was pressed", () => {
    const html = calls({ calls: { ring: { callId: "call-1", video: false }, held: null },
      answering: true });
    expect(html).toContain("Enter your password to answer.");
    expect(isPressed(html, "Accept")).toBe(true);
  });

  it("says the call ended when it did before the password was entered", () => {
    const html = calls({ ended: true });
    expect(html).toContain("That call ended before you could answer.");
    expect(byRole(html, "region", "Incoming call")).toBeNull();
  });

  it("keeps a call running behind the lock as a chip: In a call, Mute and Hang up", () => {
    const html = calls({ calls: { ring: null, held: { kind: "voice", muted: false } } });
    expect(byRole(html, "group", "In a call")).not.toBeNull();
    expect(byRole(html, "button", "Mute")).not.toBeNull();
    expect(byRole(html, "button", "Hang up")).not.toBeNull();
    expect(isPressed(html, "Mute")).toBe(false);
    const muted = calls({ calls: { ring: null, held: { kind: "dm", muted: true } } });
    expect(isPressed(muted, "Unmute")).toBe(true);
    expect(muted).not.toContain("Deniz");
  });

  it("shows a ring beside a call in progress", () => {
    const html = calls({ calls: { ring: { callId: "call-2", video: false }, held: { kind: "voice",
      muted: false } } });
    expect(byRole(html, "region", "Incoming call")).not.toBeNull();
    expect(byRole(html, "group", "In a call")).not.toBeNull();
  });

  it("speaks Turkish", () => {
    const html = calls({ calls: { ring: { callId: "call-1", video: false }, held: { kind: "voice",
      muted: false } } }, "tr");
    expect(html).toContain("Gelen arama");
    expect(html).toContain("Kabul et");
    expect(html).toContain("Aramada");
    expect(html).not.toContain("Incoming call");
  });
});

describe("what the lock layer shows for each phase", () => {
  beforeEach(() => {
    appLockStore.setState({ status: null, unreadable: false });
  });

  it("shows nothing when the app is open", () => {
    expect(render(<LockScreen phase="open" />)).toBe("");
  });

  // The lock root is empty then, and an empty root is inert (styles/features/app-lock.css: no box,
  // nothing painted, no press lands on it, no node for assistive technology; lockDom.test.ts).
  it("leaves the lock layer empty for every status that is not locked, with or without a password", () => {
    const statuses = [
      { passwordSet: false, locked: false, keysSealed: false, retryAtMs: null, seq: 0 },
      { passwordSet: true, locked: false, keysSealed: false, retryAtMs: null, seq: 1 },
      // A backoff from an earlier run of the app does not lock an unlocked app.
      { passwordSet: true, locked: false, keysSealed: false, retryAtMs: 5_000, seq: 2 },
    ];
    for (const status of statuses) {
      const phase = appLockPhaseOf({ status, unreadable: false });
      expect(phase).toBe("open");
      expect(render(<LockScreen phase={phase} />)).toBe("");
    }
  });

  it("is an opaque loading cover, without app controls, before the lock is known", () => {
    const html = render(<LockScreen phase="unknown" />);
    expect(html).toContain('data-part="cover"');
    expect(byRole(html, "status", "Loading")).not.toBeNull();
    // "Loading" is the hidden accessible name; the screen never shows the word.
    expect(textContent(parseMarkup(html)).trim()).toBe("");
  });

  it("says the lock could not be read, and offers a retry, with nothing of the app", () => {
    const html = render(<LockScreen phase="failed" />);
    expect(html).toContain("Couldn&#x27;t check the app lock");
    expect(byRole(html, "button", "Retry")).not.toBeNull();
    expect(html).not.toContain("Password");
  });

  it("is the startup prompt when the keys are sealed, and the lock screen when it locked", () => {
    const sealed = render(<LockScreen phase="sealed" />);
    expect(sealed).toContain("Welcome back");
    expect(sealed).toContain('data-kind="sealed"');
    const locked = render(<LockScreen phase="locked" />);
    expect(locked).toContain("Yappers is locked");
    expect(locked).toContain('data-kind="locked"');
    // The pre-product frame: the strip with the window controls, and the pack's stage.
    expect(locked).toContain('data-scope="pre-product"');
    expect(locked).toContain('data-role="lock"');
    expect(locked).toContain('data-scope="onboarding-stage"');
  });
});

describe("a look's art that fails", () => {
  it("falls back to the default stage instead of leaving no way to unlock", () => {
    const boundary = new LockBoundary({ fallback: "plain", children: "themed" });
    expect(boundary.render()).toBe("themed");
    boundary.state = LockBoundary.getDerivedStateFromError();
    expect(boundary.render()).toBe("plain");
  });
});
