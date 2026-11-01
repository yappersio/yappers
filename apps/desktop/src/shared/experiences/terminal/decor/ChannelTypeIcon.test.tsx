import { renderToStaticMarkup } from "react-dom/server";
import { Hash } from "lucide-react";
import { describe, expect, it } from "vitest";
import { ChannelTypeIcon } from "./ChannelTypeIcon";

describe("Threshold channel signs", () => {
  it.each([
    ["text", "message-square-text"], ["voice", "volume-2"],
    ["announcement", "megaphone"], ["private", "lock"],
  ] as const)("renders %s without changing the shared icon box", (kind, glyph) => {
    const html = renderToStaticMarkup(
      <ChannelTypeIcon kind={kind}>
        <Hash size={20} className="shared-channel-icon" data-part="icon" />
      </ChannelTypeIcon>,
    );
    expect(html).toContain(`lucide-${glyph}`);
    expect(html).toContain('width="20" height="20"');
    expect(html).toContain('data-part="icon"');
    expect(html).toContain("shared-channel-icon");
    expect(html).toContain('aria-hidden="true"');
    expect(html).not.toContain("<span");
  });
});
