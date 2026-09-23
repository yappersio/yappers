import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { I18nProvider } from "../../i18n/I18nProvider";

import { ScopedModerationDialog } from "./ScopedModerationDialog";
import type { ScopedModerationTarget } from "./scopedModerationActions";

const SPACE_ID = "a".repeat(64);
const MEMBER_ACCOUNT_ID = "b".repeat(64);
const MEMBER_NAME = MEMBER_ACCOUNT_ID.slice(0, 12);

function render(target: ScopedModerationTarget | null) {
  return renderToStaticMarkup(
    <I18nProvider initialPreference="en" systemLanguages={["en"]}>
      <ScopedModerationDialog spaceId={SPACE_ID} target={target} onClose={() => {}} />
    </I18nProvider>,
  );
}

describe("ScopedModerationDialog", () => {
  it("names the member a kick would remove, with Cancel beside the confirmation", () => {
    const html = render({ kind: "kick", accountId: MEMBER_ACCOUNT_ID });
    expect(html).toContain(`Remove ${MEMBER_NAME} from this Space?`);
    expect(html).toContain(">Remove from Space<");
    expect(html).toContain(">Cancel<");
  });

  it("names the member a ban would ban", () => {
    const html = render({ kind: "ban", accountId: MEMBER_ACCOUNT_ID });
    expect(html).toContain(`Ban ${MEMBER_NAME}?`);
    expect(html).toContain("until they&#x27;re unbanned");
    expect(html).toContain(">Ban<");
  });

  it("asks the local account to confirm its own leave", () => {
    const html = render({ kind: "leave" });
    expect(html).toContain("Leave this Space?");
    expect(html).toContain(">Leave Space<");
    expect(html).not.toContain(MEMBER_NAME);
  });

  it("holds no confirmation while nothing is chosen", () => {
    const html = render(null);
    expect(html).toContain("<dialog");
    expect(html).not.toContain("Remove from Space");
    expect(html).not.toContain("Leave Space");
  });
});
