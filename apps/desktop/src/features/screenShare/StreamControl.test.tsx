import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { ControlTextArea } from "./StreamControl";

function textArea(phone: boolean): string {
  return renderToStaticMarkup(
    <ControlTextArea
      inputRef={{ current: null }}
      phone={phone}
      onChange={() => undefined}
      onCompositionEnd={() => undefined}
      onKeyDown={() => undefined}
      onKeyUp={() => undefined}
    />,
  );
}

describe("the controller's text field", () => {
  it("never takes focus on its own", () => {
    // autofocus would pull the first keystrokes of the page into a grant the
    // person has only just accepted; focus must follow an explicit click.
    expect(textArea(false).toLowerCase()).not.toContain("autofocus");
    expect(textArea(true).toLowerCase()).not.toContain("autofocus");
    expect(textArea(false)).toContain('aria-hidden="true"');
    expect(textArea(true)).toContain('aria-hidden="false"');
  });
});
