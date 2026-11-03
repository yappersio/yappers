import { renderToStaticMarkup } from "react-dom/server";
import { beforeEach, expect, it, vi } from "vitest";
import { ErrorState } from "../../app/AppStates";
import { I18nProvider } from "../../i18n/I18nProvider";
import { AppLockOwner } from "./AppLockOwner";
import { appLockStore } from "./appLockStore";

const probe = vi.hoisted(() => ({ code: "store_corrupt", cover: vi.fn() }));
vi.mock("./lockRuntime", () => ({
  startAppLock: () => () => {}, refreshAppLockStatus: vi.fn(),
  unlockController: {
    subscribe: () => () => {},
    getState: () => ({ pending: false, problem: { code: probe.code, retryAtMs: null } }),
    clearProblem: vi.fn(),
  },
}));
vi.mock("./useLockEffects", () => ({
  useCoverApp: probe.cover, useAnswerAfterUnlock: vi.fn(),
  useIdleLock: vi.fn(), useLockShortcut: vi.fn(),
}));

beforeEach(() => {
  probe.cover.mockClear();
  appLockStore.setState({ status: {
    passwordSet: true, locked: true, keysSealed: true, retryAtMs: null, seq: 1,
  } });
});

for (const locale of ["en", "tr"] as const) {
  it(`offers the existing Start fresh surface without exposing the account (${locale})`, () => {
    probe.code = "store_corrupt";
    const html = renderToStaticMarkup(<I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      <AppLockOwner unreadable={<ErrorState code="store_corrupt" onRetry={vi.fn()} />}>
        <p>private account content</p>
      </AppLockOwner>
    </I18nProvider>);
    expect(html).toContain(locale === "en" ? "Start fresh" : "S\u0131f\u0131rdan ba\u015fla");
    expect(html).not.toContain("private account content");
    expect(probe.cover).toHaveBeenCalledWith(false);
    expect(appLockStore.getState().status?.keysSealed).toBe(true);
  });
}

it("a wrong password keeps the lock and offers no fresh-start surface", () => {
  probe.code = "app_password_wrong";
  const html = renderToStaticMarkup(<I18nProvider initialPreference="en" systemLanguages={["en"]}>
    <AppLockOwner unreadable={<p>Start fresh</p>}><p>private account content</p></AppLockOwner>
  </I18nProvider>);
  expect(html).not.toContain("Start fresh");
  expect(html).not.toContain("private account content");
  expect(probe.cover).toHaveBeenCalledWith(true);
});
