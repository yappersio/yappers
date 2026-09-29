import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole, isPressed } from "../../test/markup";
import { ChannelMuteButton, ChannelMuteToggle } from "./ChannelMuteToggle";
import { GENERAL, SPACE } from "./notificationFixtures";

function render(element: React.ReactElement, locale: "en" | "tr" = "en") {
  return renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      {element}
    </I18nProvider>,
  );
}

describe("the channel's bell", () => {
  it("is a toggle named for muting the channel, pressed while it is muted", () => {
    const open = render(<ChannelMuteButton muted={false} onToggle={() => undefined} />);
    const muted = render(<ChannelMuteButton muted onToggle={() => undefined} />);
    expect(byRole(open, "button", "Mute channel")).not.toBeNull();
    expect(isPressed(open, "Mute channel")).toBe(false);
    expect(isPressed(muted, "Mute channel")).toBe(true);
  });

  it("keeps its name in both states: the state is the pressed flag, not the words", () => {
    const muted = render(<ChannelMuteButton muted onToggle={() => undefined} />);
    expect(byRole(muted, "button", "Mute channel")).not.toBeNull();
  });

  it("draws the bell and, crossfaded in when pressed, the crossed-out bell", () => {
    const html = render(<ChannelMuteButton muted={false} onToggle={() => undefined} />);
    expect(html).toContain('data-part="icon"');
    expect(html).toContain('data-part="icon-alt"');
  });

  it("is named in Turkish", () => {
    const html = render(<ChannelMuteButton muted={false} onToggle={() => undefined} />, "tr");
    expect(byRole(html, "button", "Kanal\u{131} sessize al")).not.toBeNull();
  });

  it("reads the device's preferences: a channel that is not muted shows unpressed", () => {
    const html = render(<ChannelMuteToggle spaceId={SPACE} channelId={GENERAL} />);
    expect(isPressed(html, "Mute channel")).toBe(false);
  });
});
