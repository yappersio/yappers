// What the switcher host gives its create and join buttons (decision 2026-09-30): each its full name,
// and each its own way in -- the Spaces route with a typed intent, which opens Create a Space or
// Join a Space there (`SpacesDialogsHost`). The host is rendered under a capturing skin, and the
// bindings it hands the buttons are driven the way a click and a key press drive them.

import type { KeyboardEvent, MouseEvent } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { StaticRouter } from "react-router";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { I18nProvider } from "../../i18n/I18nProvider";
import { enCatalog } from "../../i18n/catalogs/en";
import { trCatalog } from "../../i18n/catalogs/tr";
import type { Locale } from "../../i18n/types";
import { registerDefaultDecor } from "../../shared/theme/decorSlots";
import { productRoutePaths } from "../router/routeDescriptors";
import { readSpaceIntent } from "./spaceIntents";
import { SwitcherHost } from "./SwitcherHost";
import type { SwitcherItem } from "./switcherModel";
import type { SwitcherProps } from "./useSwitcherItem";

const navigate = vi.hoisted(() => vi.fn());
vi.mock("react-router", async (importOriginal) => ({
  ...(await importOriginal<typeof import("react-router")>()),
  useNavigate: () => navigate,
}));

const ACCOUNT = "account-a";
const ITEMS: SwitcherItem[] = [
  { kind: "create", id: "create" },
  { kind: "join", id: "join" },
];
const CREATE = 0;
const JOIN = 1;

/** The skin the host renders in these tests: it keeps the props the host hands every skin. */
let captured: SwitcherProps | null = null;
registerDefaultDecor("SpaceSwitcher", (props: SwitcherProps) => {
  captured = props;
  return null;
});

/** Renders the host once and returns what it handed the skin. */
function renderHost(locale: Locale = "en"): SwitcherProps {
  captured = null;
  renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      <StaticRouter location="/home">
        <SwitcherHost accountId={ACCOUNT} data={{ items: ITEMS, status: "ready" }} />
      </StaticRouter>
    </I18nProvider>,
  );
  if (captured === null) throw new Error("the host rendered no skin");
  return captured;
}

/** The button's element, as far as the host reads it: its rectangle (a test run has no layout). */
const RECT = { x: 0, y: 0, width: 30, height: 30, top: 0, right: 30, bottom: 30, left: 0 };
const BUTTON = { getBoundingClientRect: () => RECT };

/** A pointer click on the button. */
function click(props: SwitcherProps, index: number): void {
  const event = { currentTarget: BUTTON, detail: 1 };
  props.itemProps(index).onClick(event as unknown as MouseEvent<HTMLElement>);
}

/** A key pressed on the button, with the focus on it. */
function press(props: SwitcherProps, index: number, key: string): void {
  const modifiers = { shiftKey: false, ctrlKey: false, altKey: false, metaKey: false };
  const event = { key, ...modifiers, currentTarget: BUTTON, preventDefault: vi.fn() };
  props.itemProps(index).onKeyDown(event as unknown as KeyboardEvent<HTMLElement>);
}

/** The Spaces route the last navigation went to, and the intent it carried. */
function lastOpened(): { path: unknown; intent: unknown; accountId: unknown } {
  const [path, options] = navigate.mock.lastCall as [unknown, { state: unknown }];
  const state = options.state as { accountId?: unknown };
  return { path, intent: readSpaceIntent(options.state), accountId: state.accountId };
}

beforeEach(() => {
  navigate.mockReset();
});

describe("the create and join buttons' names", () => {
  it.each([
    ["en", enCatalog.shell.switcher],
    ["tr", trCatalog.shell.switcher],
  ] as const)("are the full names of the two actions, in %s", (locale, text) => {
    const props = renderHost(locale);
    expect(props.itemProps(CREATE)["aria-label"]).toBe(text.create);
    expect(props.itemProps(JOIN)["aria-label"]).toBe(text.join);
    expect(props.itemProps(CREATE)["aria-label"]).not.toBe(props.itemProps(JOIN)["aria-label"]);
  });
});

describe("what the create and join buttons open", () => {
  it.each([
    ["create", CREATE],
    ["join", JOIN],
  ] as const)("send a click on %s to the Spaces route with that intent", (intent, index) => {
    click(renderHost(), index);
    expect(navigate).toHaveBeenCalledTimes(1);
    expect(lastOpened()).toEqual({ path: productRoutePaths.spaces, intent, accountId: ACCOUNT });
  });

  it.each([
    ["Enter", "create", CREATE],
    [" ", "create", CREATE],
    ["Enter", "join", JOIN],
    [" ", "join", JOIN],
  ] as const)("send a %j key press on the %s button the same way", (key, intent, index) => {
    press(renderHost(), index, key);
    expect(navigate).toHaveBeenCalledTimes(1);
    expect(lastOpened()).toEqual({ path: productRoutePaths.spaces, intent, accountId: ACCOUNT });
  });

  it("never asks for the other button's dialog, however often a button is pressed", () => {
    const props = renderHost();
    click(props, CREATE);
    click(props, CREATE);
    click(props, JOIN);
    click(props, JOIN);
    const intents = navigate.mock.calls.map(([, options]) => readSpaceIntent(options.state));
    expect(intents).toEqual(["create", "create", "join", "join"]);
  });

  it("opens nothing on a key that does not activate", () => {
    const props = renderHost();
    press(props, CREATE, "ArrowRight");
    press(props, JOIN, "Escape");
    expect(navigate).not.toHaveBeenCalled();
  });
});
