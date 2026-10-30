import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";
import { I18nProvider } from "../../i18n/I18nProvider";
import { ScopedModerationSection } from "./ScopedModerationSection";
import { scopedSpaceCapabilities } from "./scopedSpaceCapabilities";
import { canOpenSpaceSettings, spaceSettingsSections } from "./ScopedSpaceSettingsSections";
vi.mock("./ScopedModerationLog", () => ({ ScopedModerationLog: () => <div>log marker</div> }));
vi.mock("./ScopedReviewQueue", () => ({ ScopedReviewQueue: () => <div>queue marker</div> }));
vi.mock("./ScopedWordFilterEditor", () => ({ ScopedWordFilterEditor: () => <div>filter marker</div> }));
vi.mock("../reporting/ScopedReports", () => ({ ScopedReports: () => <div>reports marker</div> }));
describe("moderation settings permission split", () => {
  it.each(["delete_others_messages", "kick", "ban", "unban", "moderate_messages"] as const)(
    "opens the log for %s without broadening queue/filter authority", (bit) => {
      const can = scopedSpaceCapabilities({ isOwner: false, permissions: [bit] });
      expect(can.moderationLog).toBe(true);
      expect(canOpenSpaceSettings(false, [bit])).toBe(true);
      expect(spaceSettingsSections(false, [bit])).toContain("moderation");
      const html = renderToStaticMarkup(<I18nProvider initialPreference="en" systemLanguages={["en"]}>
        <ScopedModerationSection permissions={[bit]} spaceId={"a".repeat(64)} spaceName="Space" channels={[]} membersEntry={null}
          rolesEntry={null} canDeleteOthers={bit === "delete_others_messages"}
          canModerateMessages={can.moderateMessages} canPrune={false} />
      </I18nProvider>);
      expect(html).toContain("log marker");
      expect(html.includes("reports marker")).toBe(["delete_others_messages", "kick", "ban"].includes(bit));
      expect(html.includes("queue marker")).toBe(bit === "moderate_messages");
      expect(html.includes("filter marker")).toBe(bit === "moderate_messages");
    });
  it("keeps the log and settings menu absent for plain members", () => {
    expect(scopedSpaceCapabilities({ isOwner: false, permissions: ["view_channel"] }).moderationLog).toBe(false);
    expect(canOpenSpaceSettings(false, ["view_channel"])).toBe(false);
    expect(spaceSettingsSections(false, ["view_channel"])).not.toContain("moderation");
  });
});
