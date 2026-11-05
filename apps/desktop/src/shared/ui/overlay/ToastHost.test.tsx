import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, describe, expect, it } from "vitest";

import { I18nProvider } from "../../../i18n/I18nProvider";
import { parseMarkup, textContent, type MarkupNode } from "../../../test/markup";
import { ToastHost } from "./ToastHost";
import { toastStore } from "./toast";
import { EMPTY_DECK } from "./toastQueue";

function parts(node: MarkupNode, name: string): MarkupNode[] {
  const found = node.attrs["data-scope"] === "toast" && node.attrs["data-part"] === name ? [node] : [];
  return found.concat(node.children.flatMap((child) => parts(child, name)));
}
afterEach(() => toastStore.setState(EMPTY_DECK, true));

describe("Toast title bounds without truncating its accessible content", () => {
  it.each(["en", "tr"] as const)("keeps the complete %s title in DOM and group naming without a native title attribute", (locale) => {
    const title = (locale === "en" ? "The selected operation could not finish; retry when the connection returns. " : "Seçilen işlem tamamlanamadı; bağlantı geri geldiğinde yeniden dene. ").repeat(12);
    const description = "C:/old-data/location remains unchanged. C:/current-data/location was selected.";
    toastStore.setState({ toasts: [{ id: "bounded-copy", options: { tone: "warning", title, description }, count: 1,
      hovered: false, remaining: null, runningSince: null, closing: false }] }, true);
    const html = renderToStaticMarkup(<I18nProvider initialPreference={locale} systemLanguages={[locale]}><ToastHost portal={false} /></I18nProvider>);
    const root = parseMarkup(html);
    const titleNode = parts(root, "title")[0];
    expect(titleNode.attrs.title).toBeUndefined();
    expect(textContent(titleNode)).toBe(title);
    expect(parts(root, "root")[0].attrs["aria-labelledby"]).toBe(titleNode.attrs.id);
    expect(textContent(parts(root, "description")[0])).toBe(description);
    expect(parts(root, "close")).toHaveLength(1);
  });

});
