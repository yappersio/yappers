import { describe, expect, it, vi } from "vitest";

const { readFileSync } = await vi.importActual<{ readFileSync(path: URL, encoding: "utf8"): string }>("node:fs");
const layout = readFileSync(new URL("../../styles/features/spaces-channel.css", import.meta.url), "utf8");
const terminal = readFileSync(new URL("../../styles/skins/shell-terminal.css", import.meta.url), "utf8");

function rule(css: string, selector: string): string {
  const at = css.indexOf(`\n${selector} {`);
  if (at < 0) return "";
  const open = css.indexOf("{", at);
  return css.slice(open + 1, css.indexOf("}", open));
}

// 70e97888e/057fcd719 gave every title row two rows; the looks that set a title-row `gap`
// (Night, Lens, Horizon, Pixel, Relay) then opened an empty second row under a name with no
// topic, and the name and its icon sat 3-6 px off the header's centre (measured in the preview).
describe("the channel header's title row", () => {
  it("has one row without a topic and a second row only for a topic", () => {
    expect(rule(layout, ".hub-scope-channel-header.hub-part-title-row")).toMatch(/grid-template-rows:\s*auto;/u);
    expect(rule(layout, ".hub-scope-channel-header.hub-part-title-row:has(> .hub-part-topic)")).toMatch(
      /grid-template-rows:\s*auto auto;/u,
    );
  });

  it("keeps Terminal's topic inline on the name's line", () => {
    expect(terminal).toMatch(/\.hub-scope-channel-header\.hub-part-topic \{[^}]*grid-area:\s*1 \/ 3;/u);
  });
});
