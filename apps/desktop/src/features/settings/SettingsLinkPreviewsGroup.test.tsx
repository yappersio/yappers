import type { ComponentProps } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, describe, expect, it, vi } from "vitest";

import { I18nProvider } from "../../i18n/I18nProvider";
import type { ConfirmRequest } from "../../shared/ui/overlay/confirmQueue";
import {
  byRole,
  countRole,
  isChecked,
  parseMarkup,
  textContent,
  type MarkupNode,
} from "../../test/markup";
import { DEFAULT_LINK_POLICY, linkPolicyStore } from "../messageBody/linkPolicyStore";

import { LinkPreviewsView, SettingsLinkPreviewsGroup } from "./SettingsLinkPreviewsGroup";

/** What the container hands the controls, and what the store says it reads. */
const seen = vi.hoisted(() => ({
  host: { setting: { previews: true, choice: null, allowed: true } as { previews: boolean; choice: boolean | null; allowed: boolean } | null, loading: false, error: null as string | null },
  privacy: { connectionPrivacy: "standard" as "standard" | "private" },
  trusted: [] as string[],
  onPreviewsChange: null as ((next: boolean) => void) | null,
  onUntrust: null as ((host: string) => void) | null,
  confirmRequest: null as ConfirmRequest | null,
}));

vi.mock("../../shared/ui/overlay/useConfirm", () => ({
  useConfirm: () => (request: ConfirmRequest) => {
    seen.confirmRequest = request;
    return Promise.resolve({ status: "cancelled" });
  },
}));

vi.mock("../messageBody/linkPolicyStore", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../messageBody/linkPolicyStore")>()),
  useTrustedHosts: () => seen.trusted,
}));

vi.mock("../messageBody/linkPreviewsSettingsStore", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../messageBody/linkPreviewsSettingsStore")>()),
  useLinkPreviewsSetting: () => seen.host,
}));

vi.mock("../connectionPrivacy/connectionPrivacyStore", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../connectionPrivacy/connectionPrivacyStore")>()),
  useConnectionPrivacy: () => ({ settings: seen.privacy, error: null }),
}));

vi.mock("../../shared/ui/primitive/HubSwitch", async (importOriginal) => {
  const original = await importOriginal<typeof import("../../shared/ui/primitive/HubSwitch")>();
  return {
    ...original,
    HubSwitch: (props: ComponentProps<typeof original.HubSwitch>) => {
      seen.onPreviewsChange = props.onCheckedChange ?? null;
      return <original.HubSwitch {...props} />;
    },
  };
});

vi.mock("../../shared/ui/primitive/HubButton", async (importOriginal) => {
  const original = await importOriginal<typeof import("../../shared/ui/primitive/HubButton")>();
  return {
    ...original,
    HubIconButton: (props: ComponentProps<typeof original.HubIconButton>) => {
      if (props.label === "Stop trusting docs.example.com") {
        seen.onUntrust = () => props.onClick?.({} as never);
      }
      return <original.HubIconButton {...props} />;
    },
  };
});

const ACCOUNT_ID = "a".repeat(64);
const OTHER_ACCOUNT_ID = "b".repeat(64);

function drawView(
  props: Partial<ComponentProps<typeof LinkPreviewsView>> = {},
  locale: "en" | "tr" = "en",
): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      <LinkPreviewsView
        previews
        trusted={[]}
        onPreviewsChange={() => {}}
        onUntrust={() => {}}
        {...props}
      />
    </I18nProvider>,
  );
}

function all(html: string, match: (node: MarkupNode) => boolean): MarkupNode[] {
  const found: MarkupNode[] = [];
  const visit = (node: MarkupNode) => {
    if (node.tag !== "#text" && match(node)) found.push(node);
    node.children.forEach(visit);
  };
  visit(parseMarkup(html));
  return found;
}

describe("the link previews group", () => {
  it("is a device group with the previews switch, as the host says", () => {
    const html = drawView();
    expect(html).toContain("Link previews");
    expect(html).toContain("Previews for links you send and receive.");
    expect(isChecked(html, "Use link previews")).toBe(true);
    expect(isChecked(drawView({ previews: false }), "Use link previews")).toBe(false);
  });

  it("says who contacts the site: the Yappers servers, never the reader or your address", () => {
    const html = drawView();
    expect(html).toContain("built through Yappers servers");
    expect(html).toContain("the site sees the server, never your address");
    expect(html).toContain("Readers never contact the site");
    expect(html).toContain("You also see the previews others send.");
    expect(html).not.toContain("Sites can see your IP.");
  });

  it("says in Private mode that no previews are built, and keeps the switch usable", () => {
    const html = drawView({ unavailable: true, previews: false });
    expect(html).toContain("In Private mode no previews are built for your links.");
    expect(html).toContain("You still see the ones others send.");
    expect(html).not.toContain('disabled=""');
  });

  it("says no site is trusted yet, with nothing to remove", () => {
    const html = drawView();
    expect(html).toContain("No trusted sites yet.");
    expect(all(html, (node) => node.tag === "ul")).toHaveLength(0);
    expect(byRole(html, "button")).toBeNull();
  });

  it("lists each trusted site with a button that stops trusting it", () => {
    const html = drawView({ trusted: ["docs.example.com", "xn--bcher-kva.example"] });
    expect(html).toContain("Links to these sites open without asking.");
    expect(html).not.toContain("No trusted sites yet.");
    expect(countRole(html, "listitem")).toBe(2);
    expect(byRole(html, "list", "Trusted sites")).not.toBeNull();
    const first = byRole(html, "button", "Stop trusting docs.example.com");
    const second = byRole(html, "button", "Stop trusting xn--bcher-kva.example");
    expect(first).not.toBeNull();
    expect(second).not.toBeNull();
    const hosts = all(html, (node) => node.tag === "span" && node.attrs["dir"] === "ltr");
    expect(hosts.map((host) => textContent(host))).toEqual([
      "docs.example.com",
      "xn--bcher-kva.example",
    ]);
  });

  it("speaks Turkish, with none of the English left", () => {
    const html = drawView({ trusted: ["docs.example.com"] }, "tr");
    const previews = "Ba\u{011f}lant\u{0131} \u{f6}nizlemelerini kullan";
    expect(isChecked(html, previews)).toBe(true);
    expect(html).not.toContain("Use link previews");
    const untrust = "docs.example.com sitesine g\u{fc}venmeyi b\u{0131}rak";
    expect(byRole(html, "button", untrust)).not.toBeNull();
  });
});

describe("the group on this device", () => {
  afterEach(() => {
    seen.host = { setting: { previews: true, choice: null, allowed: true }, loading: false, error: null };
    seen.privacy = { connectionPrivacy: "standard" };
    seen.trusted = [];
    seen.onPreviewsChange = null;
    seen.onUntrust = null;
    seen.confirmRequest = null;
    linkPolicyStore.setState({ policy: DEFAULT_LINK_POLICY, saveFailed: false });
  });

  function drawGroup(): string {
    return renderToStaticMarkup(
      <I18nProvider initialPreference="en" systemLanguages={["en"]}>
        <SettingsLinkPreviewsGroup accountId={ACCOUNT_ID} />
      </I18nProvider>,
    );
  }

  it("shows what the host holds for this device", () => {
    seen.host = { setting: { previews: false, choice: false, allowed: true }, loading: false, error: null };
    seen.trusted = ["docs.example.com"];
    const html = drawGroup();
    expect(isChecked(html, "Use link previews")).toBe(false);
    expect(byRole(html, "button", "Stop trusting docs.example.com")).not.toBeNull();
  });

  it("says in Private mode that no previews are built, with the switch still usable", () => {
    seen.host = { setting: { previews: false, choice: null, allowed: false }, loading: false, error: null };
    seen.privacy = { connectionPrivacy: "private" };
    const html = drawGroup();
    expect(isChecked(html, "Use link previews")).toBe(false);
    expect(html).toContain("In Private mode no previews are built for your links.");
    expect(html).not.toContain('disabled=""');
  });

  it("takes trust back for this account only after confirmation", async () => {
    linkPolicyStore.getState().trustHost(ACCOUNT_ID, "docs.example.com");
    linkPolicyStore.getState().trustHost(OTHER_ACCOUNT_ID, "docs.example.com");
    seen.trusted = ["docs.example.com"];
    drawGroup();
    seen.onUntrust?.("docs.example.com");
    expect(linkPolicyStore.getState().policy.trusted[ACCOUNT_ID]).toEqual(["docs.example.com"]);
    expect(seen.confirmRequest?.title).toBe("Stop trusting docs.example.com?");
    expect(seen.confirmRequest?.tone).toBe("danger");
    await seen.confirmRequest?.action?.(new AbortController().signal);
    expect(linkPolicyStore.getState().policy.trusted[ACCOUNT_ID]).toBeUndefined();
    const { trusted } = linkPolicyStore.getState().policy;
    expect(trusted[OTHER_ACCOUNT_ID]).toEqual(["docs.example.com"]);
  });
});
