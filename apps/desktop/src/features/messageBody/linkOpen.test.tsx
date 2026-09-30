import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";

import { enCatalog } from "../../i18n/catalogs/en";
import { I18nProvider } from "../../i18n/I18nProvider";
import { linkFacts } from "../../shared/ui/composite/messageMarkup/linkSyntax";
import type { Confirm, ConfirmRequest, ConfirmResult } from "../../shared/ui/overlay/useConfirm";
import { parseMarkup, textContent } from "../../test/markup";

import { createLinkOpener, linkConfirmRequest, type LinkOpenDependencies } from "./linkOpen";

const text = enCatalog.messageBody.link;

/** A confirmation the test answers itself, keeping the requests it was asked. */
function fakeConfirm(answer: ConfirmResult<unknown>["status"] = "confirmed") {
  const asked: ConfirmRequest<unknown>[] = [];
  let release: (() => void) | null = null;
  const confirm = (async (request: ConfirmRequest<unknown>) => {
    asked.push(request);
    await new Promise<void>((resolve) => {
      release = resolve;
    });
    if (answer === "confirmed") await request.action?.(new AbortController().signal);
    return { status: answer } as ConfirmResult<unknown>;
  }) as Confirm;
  return { confirm, asked, answerNow: () => release?.() };
}

interface SetupOptions {
  trusted?: string[];
  openFails?: boolean;
  answer?: ConfirmResult<unknown>["status"];
}

function setup(options: SetupOptions = {}) {
  const { confirm, asked, answerNow } = fakeConfirm(options.answer);
  const trusted = new Set(options.trusted ?? []);
  const open = vi.fn(async (_href: string) => {
    if (options.openFails === true) throw new Error("not allowed");
  });
  const trust = vi.fn((host: string) => void trusted.add(host));
  const failed = vi.fn();
  const dependencies: LinkOpenDependencies = {
    accountId: "account-1",
    isTrusted: (host) => trusted.has(host),
    trust,
    open,
    confirm,
    text,
    failed,
  };
  return { opener: createLinkOpener(dependencies), open, trust, failed, asked, answerNow };
}

function detailsHtml(request: ConfirmRequest<unknown>): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference="en" systemLanguages={["en"]}>
      {request.details}
    </I18nProvider>,
  );
}

describe("a link to a site nobody trusted asks first", () => {
  it("asks 'Open this link?' with the whole address, and opens only after the answer", async () => {
    const { opener, open, asked, answerNow } = setup();
    const address = "https://docs.example.com/guide?page=2";
    const outcome = opener(address, address);
    await Promise.resolve();
    expect(asked).toHaveLength(1);
    expect(asked[0]?.title).toBe("Open this link?");
    expect(asked[0]?.confirmLabel).toBe("Open link");
    expect(open).not.toHaveBeenCalled();
    answerNow();
    await expect(outcome).resolves.toBe("opened");
    expect(open).toHaveBeenCalledWith("https://docs.example.com/guide?page=2");
  });

  it("does nothing when the reader turns it down", async () => {
    const { opener, open, trust, asked, answerNow } = setup({ answer: "cancelled" });
    const outcome = opener("https://example.com/", "https://example.com/");
    await Promise.resolve();
    expect(asked).toHaveLength(1);
    answerNow();
    await expect(outcome).resolves.toBe("declined");
    expect(open).not.toHaveBeenCalled();
    expect(trust).not.toHaveBeenCalled();
  });

  it("shows the address with its site apart and offers to trust that site", async () => {
    const { opener, asked } = setup();
    void opener("https://docs.example.com:8443/guide", "https://docs.example.com:8443/guide");
    await Promise.resolve();
    const html = detailsHtml(asked[0]!);
    const host = parseMarkup(html);
    expect(textContent(host)).toContain("https://docs.example.com:8443/guide");
    expect(html).toContain('data-part="address-host"');
    expect(html).toContain("<strong");
    expect(html).toContain("docs.example.com</strong>");
    expect(html).toContain("Trust docs.example.com");
    expect(html).not.toContain("Browsers see it as");
  });
});

describe("trusting a site from the question", () => {
  const facts = linkFacts("https://example.com/", "https://example.com/")!;

  it("trusts the site when it opened and the reader ticked the box", async () => {
    const trust = vi.fn();
    const open = vi.fn(async () => {});
    const request = linkConfirmRequest(facts, { trust: true }, { trust, open, text });
    await expect(request.action?.(new AbortController().signal)).resolves.toEqual({ ok: true });
    expect(open).toHaveBeenCalledWith("https://example.com/");
    expect(trust).toHaveBeenCalledWith("example.com");
  });

  it("trusts nothing when the box was not ticked", async () => {
    const trust = vi.fn();
    const request = linkConfirmRequest(
      facts,
      { trust: false },
      { trust, open: async () => {}, text },
    );
    await request.action?.(new AbortController().signal);
    expect(trust).not.toHaveBeenCalled();
  });

  it("says in the dialog that the link could not be opened, and trusts nothing yet", async () => {
    const trust = vi.fn();
    const request = linkConfirmRequest(
      facts,
      { trust: true },
      {
        trust,
        open: async () => {
          throw new Error("not allowed");
        },
        text,
      },
    );
    await expect(request.action?.(new AbortController().signal)).resolves.toEqual({
      ok: false,
      message: "The link couldn't be opened.",
    });
    expect(trust).not.toHaveBeenCalled();
  });
});

describe("a link to a trusted site", () => {
  it("opens at once, without a question", async () => {
    const { opener, open, asked } = setup({ trusted: ["example.com"] });
    await expect(opener("https://example.com/a", "https://example.com/a")).resolves.toBe("opened");
    expect(open).toHaveBeenCalledWith("https://example.com/a");
    expect(asked).toHaveLength(0);
  });

  it("does not open a neighbour: only the exact host counts", async () => {
    const { opener, asked, answerNow } = setup({ trusted: ["example.com"] });
    void opener("https://evil.example.com/", "https://evil.example.com/");
    await Promise.resolve();
    expect(asked).toHaveLength(1);
    answerNow();
  });

  it("says so when the browser could not be reached", async () => {
    const { opener, failed } = setup({ trusted: ["example.com"], openFails: true });
    await expect(opener("https://example.com/", "https://example.com/")).resolves.toBe("failed");
    expect(failed).toHaveBeenCalledWith("The link couldn't be opened.");
  });

  it("still asks when the address hides behind credentials, and offers no trust", async () => {
    const { opener, open, asked, answerNow } = setup({ trusted: ["evil.example"] });
    const address = "https://accounts.google.com@evil.example/login";
    void opener(address, address);
    await Promise.resolve();
    expect(asked).toHaveLength(1);
    expect(open).not.toHaveBeenCalled();
    const html = detailsHtml(asked[0]!);
    expect(html).toContain("This address has a user name before the site");
    expect(html).not.toContain("Trust evil.example");
    expect(html).toContain("evil.example</strong>");
    answerNow();
  });
});

describe("a site written with other letters", () => {
  it("shows the ASCII form the browser resolves it by, and trusts that form", async () => {
    const written = "https://\u043f\u0440\u0438\u043c\u0435\u0440.\u0440\u0444/x";
    const { opener, trust, asked, answerNow } = setup();
    const outcome = opener(new URL(written).href, written);
    await Promise.resolve();
    const html = detailsHtml(asked[0]!);
    expect(html).toContain("\u043f\u0440\u0438\u043c\u0435\u0440.\u0440\u0444</strong>");
    expect(html).toContain("Browsers see it as xn--e1afmkfd.xn--p1ai");
    answerNow();
    await outcome;
    expect(trust).not.toHaveBeenCalled();
  });
});

describe("an address that is no web address", () => {
  it("is refused without a question or an opening", async () => {
    const { opener, open, asked } = setup();
    for (const url of [
      "javascript:run(1)",
      "file:///C:/Windows/notepad.exe",
      "ftp://example.com/",
      "mailto:a@b.example",
      "data:text/html,hi",
      "example.com",
      "",
    ]) {
      await expect(opener(url, url), url).resolves.toBe("refused");
    }
    expect(open).not.toHaveBeenCalled();
    expect(asked).toHaveLength(0);
  });
});

describe("two presses on one link", () => {
  it("ask one question, and both get its answer", async () => {
    const { opener, open, asked, answerNow } = setup();
    const first = opener("https://example.com/x", "https://example.com/x");
    const second = opener("https://example.com/x", "https://example.com/x");
    await Promise.resolve();
    expect(asked).toHaveLength(1);
    answerNow();
    await expect(first).resolves.toBe("opened");
    await expect(second).resolves.toBe("opened");
    expect(open).toHaveBeenCalledTimes(1);
  });

  it("ask again once the first question is settled", async () => {
    const { opener, asked, answerNow } = setup();
    const first = opener("https://example.com/y", "https://example.com/y");
    await Promise.resolve();
    answerNow();
    await first;
    void opener("https://example.com/y", "https://example.com/y");
    await Promise.resolve();
    expect(asked).toHaveLength(2);
    answerNow();
  });

  it("are two questions for two addresses", async () => {
    const { opener, asked, answerNow } = setup();
    void opener("https://example.com/one", "https://example.com/one");
    void opener("https://example.com/two", "https://example.com/two");
    await Promise.resolve();
    expect(asked).toHaveLength(2);
    answerNow();
  });
});
