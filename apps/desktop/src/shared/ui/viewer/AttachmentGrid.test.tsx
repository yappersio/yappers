import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { I18nProvider } from "../../../i18n/I18nProvider";

import { AttachmentGrid, attachmentGridShape, renderAttachments } from "./AttachmentGrid";

const html = (count: number) => renderToStaticMarkup(
  <I18nProvider initialPreference="en" systemLanguages={["en"]}>
    <AttachmentGrid tiles={Array.from({ length: count }, (_, index) => <i key={index} data-picture={index} />)} />
  </I18nProvider>,
);

describe("AttachmentGrid", () => {
  it("shows up to four tiles and counts the rest", () => {
    expect(attachmentGridShape(2)).toEqual({ shown: 2, more: 0 });
    expect(attachmentGridShape(4)).toEqual({ shown: 4, more: 0 });
    expect(attachmentGridShape(7)).toEqual({ shown: 4, more: 3 });
  });

  it("lays two, three and four pictures out by count, with no +N", () => {
    for (const count of [2, 3, 4]) {
      const markup = html(count);
      expect(markup).toContain(`data-count="${count}"`);
      expect(markup).not.toContain('data-part="more"');
      expect(markup).not.toContain("data-hidden");
    }
  });

  it("puts a +N on the fourth tile and hides the pictures past it, still mounted for the viewer", () => {
    const markup = html(6);
    expect(markup).toContain('data-count="4"');
    expect(markup).toContain("+2");
    expect(markup).toContain("2 more pictures");
    expect(markup.match(/data-hidden/g)).toHaveLength(2);
    expect(markup.match(/data-picture=/g)).toHaveLength(6);
  });
});

describe("renderAttachments", () => {
  const file = (name: string, mediaType: string) => ({ name, mediaType });
  const render = (files: { name: string; mediaType: string }[]) => renderToStaticMarkup(
    <I18nProvider initialPreference="en" systemLanguages={["en"]}>
      {renderAttachments(files, (item) => <b key={item.name} data-file={item.name} />)}
    </I18nProvider>,
  );

  it("keeps one picture, or pictures among too few, as plain files", () => {
    expect(render([file("a.png", "image/png"), file("n.pdf", "application/pdf")])).not.toContain("attachment-grid");
  });

  it("grids two or more pictures and leaves files and GIFs as rows after the grid", () => {
    const markup = render([
      file("n.pdf", "application/pdf"), file("a.png", "image/png"),
      file("g.gif", "image/gif"), file("b.jpg", "image/jpeg"),
    ]);
    expect(markup).toContain('data-count="2"');
    expect(markup.indexOf('data-file="a.png"')).toBeLessThan(markup.indexOf('data-file="n.pdf"'));
    expect(markup.indexOf('data-file="n.pdf"')).toBeGreaterThan(markup.indexOf('data-file="b.jpg"'));
    expect(markup).toContain('data-file="g.gif"');
  });
});
