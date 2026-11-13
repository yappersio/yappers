import type { KeyboardEvent, MouseEvent } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, describe, expect, it, vi } from "vitest";

import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole } from "../../test/markup";

import {
  useVoiceParticipantMenu,
  VoiceLocalMuteBadge,
  type VoiceParticipantMenu,
  type VoiceParticipantMenuTarget,
} from "./ScopedVoiceParticipantMenu";
import { scopedVoicePeerVolumesStore } from "./scopedVoicePeerVolumes";

const MERT = "5".repeat(64);
const LENA = "6".repeat(64);
const SPACE_ID = "1".repeat(64);

const remote: VoiceParticipantMenuTarget = {
  accountId: MERT,
  name: "Mert Kaya",
  isLocal: false,
  spaceId: SPACE_ID,
};

/** Renders a row that spreads the hook's props, and hands back the menu it was given. */
function render(target: VoiceParticipantMenuTarget, locale: "en" | "tr" = "en") {
  const seen: VoiceParticipantMenu[] = [];
  function Row() {
    const menu = useVoiceParticipantMenu(target);
    seen.push(menu);
    return (
      <li data-testid="row" {...menu.targetProps}>
        {target.name}
        {menu.layer}
      </li>
    );
  }
  const html = renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      <Row />
    </I18nProvider>,
  );
  const menu = seen.at(-1);
  if (menu === undefined) throw new Error("the row did not render");
  return { html, menu };
}

/** A pointer event on `target` whose element contains `inside`. */
function pointerEvent(inside: boolean) {
  return {
    target: {},
    currentTarget: { contains: () => inside, focus: vi.fn() },
    clientX: 40,
    clientY: 60,
    preventDefault: vi.fn(),
  };
}

function keyEvent(key: string, shiftKey: boolean, own: boolean) {
  const element = { getBoundingClientRect: () => ({ left: 8, bottom: 30 }) };
  return {
    key,
    shiftKey,
    target: own ? element : {},
    currentTarget: element,
    preventDefault: vi.fn(),
  };
}

afterEach(() => {
  scopedVoicePeerVolumesStore.setState({ volumes: {}, failures: {} });
});

describe("useVoiceParticipantMenu", () => {
  it("makes anyone else's row a stop of the keyboard, with the menu closed", () => {
    const { html, menu } = render(remote);
    expect(html).toBe('<li data-testid="row" tabindex="0">Mert Kaya</li>');
    expect(menu.available).toBe(true);
    expect(menu.layer).toBeNull();
    expect(menu.targetProps.onContextMenu).toBeTypeOf("function");
    expect(menu.targetProps.onKeyDown).toBeTypeOf("function");
  });

  it("gives this device's own row no menu: there is nothing to turn down in oneself", () => {
    const { html, menu } = render({ ...remote, isLocal: true });
    expect(html).toBe('<li data-testid="row">Mert Kaya</li>');
    expect(menu.available).toBe(false);
    expect(menu.targetProps).toEqual({});
    expect(menu.layer).toBeNull();
  });

  it("takes a right-click on the row, moving focus to it first", () => {
    const { menu } = render(remote);
    const event = pointerEvent(true);
    menu.targetProps.onContextMenu?.(event as unknown as MouseEvent<HTMLElement>);
    expect(event.preventDefault).toHaveBeenCalledTimes(1);
    expect(event.currentTarget.focus).toHaveBeenCalledWith({ preventScroll: true });
  });

  it("leaves a right-click that comes from inside the open menu alone", () => {
    const { menu } = render(remote);
    const event = pointerEvent(false);
    menu.targetProps.onContextMenu?.(event as unknown as MouseEvent<HTMLElement>);
    expect(event.preventDefault).not.toHaveBeenCalled();
    expect(event.currentTarget.focus).not.toHaveBeenCalled();
  });

  it.each([
    ["the Menu key", "ContextMenu", false],
    ["Shift+F10", "F10", true],
  ])("opens on %s pressed on the row itself", (_label, key, shiftKey) => {
    const { menu } = render(remote);
    const event = keyEvent(key, shiftKey, true);
    menu.targetProps.onKeyDown?.(event as unknown as KeyboardEvent<HTMLElement>);
    expect(event.preventDefault).toHaveBeenCalledTimes(1);
  });

  it.each([
    ["F10 alone", "F10", false, true],
    ["Enter", "Enter", false, true],
    ["the Menu key pressed inside the row", "ContextMenu", false, false],
    ["Shift+F10 pressed inside the row", "F10", true, false],
  ])("ignores %s", (_label, key, shiftKey, own) => {
    const { menu } = render(remote);
    const event = keyEvent(key, shiftKey, own);
    menu.targetProps.onKeyDown?.(event as unknown as KeyboardEvent<HTMLElement>);
    expect(event.preventDefault).not.toHaveBeenCalled();
  });

  it("makes the row of a person met outside any Space a target too", () => {
    const { html, menu } = render({ ...remote, spaceId: null });
    expect(html).toContain('tabindex="0"');
    expect(menu.layer).toBeNull();
  });
});

describe("VoiceLocalMuteBadge", () => {
  function badge(scope: string, locale: "en" | "tr" = "en") {
    return renderToStaticMarkup(
      <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
        <VoiceLocalMuteBadge scope={scope} />
      </I18nProvider>,
    );
  }

  it("is a flag in words for assistive technology, in the language of the app", () => {
    const html = badge("voice-participant");
    expect(byRole(html, "img", "Muted for you")).not.toBeNull();
    expect(html).toContain('data-scope="voice-participant"');
    expect(html).toContain('data-part="flag"');
    expect(html).toContain('data-flag="local-mute"');
    const turkish = byRole(badge("voice-participant", "tr"), "img", "Senin için sessizde");
    expect(turkish).not.toBeNull();
  });

  it("names the surface it stands in", () => {
    expect(badge("voice-tile")).toContain('data-scope="voice-tile"');
    expect(badge("voice-list-row")).toContain('data-scope="voice-list-row"');
    expect(badge("voice-session")).toContain('data-scope="voice-session"');
  });
});

describe("the store behind VoiceLocalMuteFlag", () => {
  it("holds a mute only for the person who is muted, and drops a default volume", () => {
    const { setVolume } = scopedVoicePeerVolumesStore.getState();
    setVolume(MERT, { gainPercent: 100, muted: true });
    setVolume(LENA, { gainPercent: 30, muted: false });
    const { volumes } = scopedVoicePeerVolumesStore.getState();
    expect(volumes[MERT]?.muted).toBe(true);
    expect(volumes[LENA]?.muted).toBe(false);
    setVolume(MERT, { gainPercent: 100, muted: false });
    expect(scopedVoicePeerVolumesStore.getState().volumes[MERT]).toBeUndefined();
  });
});
