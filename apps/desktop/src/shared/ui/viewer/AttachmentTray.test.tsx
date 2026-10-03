import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { I18nProvider } from "../../../i18n/I18nProvider";
import type { Locale } from "../../../i18n/types";
import { byRole, countRole } from "../../../test/markup";

import { AttachmentTray, type AttachmentTrayProps } from "./AttachmentTray";
import { ATTACHMENT_MAX_FILE_BYTES } from "./trayModel";

const FILES = [
  { fileName: "tokyo-tower-at-dusk.jpg", sizeBytes: 2_904_113 },
  { fileName: "route-planner.ts", sizeBytes: 1_096 },
  { fileName: "kamakura-guide.pdf", sizeBytes: 2_097_152 },
];

function render(overrides: Partial<AttachmentTrayProps> = {}, locale: Locale = "en"): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      <AttachmentTray
        files={FILES}
        disabled={false}
        removingIndex={null}
        clearing={false}
        onRemove={() => {}}
        onClear={() => {}}
        {...overrides}
      />
    </I18nProvider>,
  );
}

describe("AttachmentTray", () => {
  it("is a named list with one card per file: its type glyph, name and size", () => {
    const html = render();
    expect(byRole(html, "list", "Attached files")).not.toBeNull();
    expect(countRole(html, "listitem")).toBe(3);
    expect(html).toContain("tokyo-tower-at-dusk.jpg");
    expect(html).toContain("JPG \u{b7} 2.8 MB");
    expect(html).toContain("TS \u{b7} 1.1 KB");
    expect(html).toContain('data-icon="image"');
    expect(html).toContain('data-icon="code"');
    expect(html).toContain('data-icon="document"');
  });

  it("shortens a long name in the middle, keeping the extension whole", () => {
    const html = render({
      files: [{ fileName: "raw-footage-shonan-2026-full-day-take-1.mov", sizeBytes: 5_000_000 }],
    });
    expect(html).toContain('data-part="start" class="hub-has-scope hub-scope-file-name hub-has-part hub-part-start">raw-footage-shonan-2026-full-day-<');
    expect(html).toContain('data-part="end" class="hub-has-scope hub-scope-file-name hub-has-part hub-part-end">take-1.mov<');
  });

  it("names each remove button after its file", () => {
    const html = render();
    for (const file of FILES) expect(byRole(html, "button", `Remove ${file.fileName}`), file.fileName).not.toBeNull();
  });

  it("shows a spinner in place of the remove glyph while that file's removal runs", () => {
    const html = render({ removingIndex: 1 });
    expect(byRole(html, "status", "Removing\u{2026}")).not.toBeNull();
    expect(countRole(html, "status")).toBe(1);
    expect(html.match(/data-removing=""/g)).toHaveLength(1);
  });

  it("blocks removal while work runs, but keeps the buttons focusable and named", () => {
    const html = render({ disabled: true });
    expect(html.match(/aria-disabled="true"/g)?.length).toBeGreaterThanOrEqual(4);
    expect(byRole(html, "button", "Remove route-planner.ts")).not.toBeNull();
  });

  it("marks an empty file as an error and a file over the limit as too large, in the note's place", () => {
    const html = render({
      files: [
        { fileName: "empty-notes.txt", sizeBytes: 0 },
        { fileName: "raw-footage.mov", sizeBytes: ATTACHMENT_MAX_FILE_BYTES + 1 },
        { fileName: "fine.txt", sizeBytes: 12 },
      ],
    });
    expect(html.match(/data-state="error"/g)).toHaveLength(1);
    expect(html.match(/data-state="too-large"/g)).toHaveLength(1);
    expect(html.match(/data-state="ok"/g)).toHaveLength(1);
    expect(html).toContain("Empty file");
    expect(html).toContain("Over the 64 GB limit");
    expect(html).not.toContain("TXT \u{b7} 0 B");
  });

  it("offers Remove all only with two files or more, and shows it busy while it clears", () => {
    expect(byRole(render(), "button", "Remove all")).not.toBeNull();
    expect(byRole(render({ files: [FILES[0]!] }), "button", "Remove all")).toBeNull();
    expect(render({ clearing: true })).toContain('aria-busy="true"');
  });

  it("names a hostile file's remove button without the bidi override", () => {
    const html = render({ files: [{ fileName: "invoice\u{202e}gnp.exe", sizeBytes: 90 }] });
    expect(html).not.toContain("\u{202e}");
    expect(byRole(html, "button", "Remove invoicegnp.exe")).not.toBeNull();
  });

  it("speaks Turkish", () => {
    const html = render({}, "tr");
    expect(byRole(html, "list", "Eklenen dosyalar")).not.toBeNull();
    expect(byRole(html, "button", "route-planner.ts dosyas\u{131}n\u{131} kald\u{131}r")).not.toBeNull();
    expect(byRole(html, "button", "T\u{fc}m\u{fc}n\u{fc} kald\u{131}r")).not.toBeNull();
  });
});
