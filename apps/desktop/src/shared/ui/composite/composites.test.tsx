import type { ReactElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import {
  accessibleDescriptionOf,
  accessibleNameOf,
  byRole,
  countRole,
  describedBy,
  hasPart,
  parseMarkup,
  type MarkupNode,
} from "../../../test/markup";
import type { FileIcon } from "../../files/fileKind";
import { FileTypeIcon } from "../viewer/FileTypeIcon";
import { HubAttachmentCard, splitFileName, type AttachmentCardState } from "./HubAttachmentCard";
import { HubComposer, type HubComposerProps } from "./HubComposer";
import { HubDeliveryTick } from "./HubDeliveryTick";
import { HubMessageGroup } from "./HubMessageGroup";
import { HubMessageRow, type MessageRowContent } from "./HubMessageRow";
import { HubTimeline, type HubTimelineProps } from "./HubTimeline";
import { DELIVERY_TICK_STATES } from "./deliveryTickModel";

// Strings are props fed from the catalogs; the tests pass English and Turkish copy to check
// that nothing is hard-coded and that longer Turkish labels land in the same parts.
const COPY = {
  en: {
    sent: "Sent",
    delivered: "Delivered",
    deliveredDescription: "Delivered to a device of another person",
    edited: "edited",
    deleted: "Message deleted",
    pending: "Waiting for a peer who has this message",
    malformed: "This message couldn't be read",
    send: "Send",
    saveEdit: "Save edit",
    sending: "Sending...",
    confirmed: "Sent",
    retry: "Retry",
    attach: "Attach files",
    placeholder: "Message #general",
    inputLabel: "Message #general",
    readOnly: "You can read this channel but not write in it.",
    editing: "Editing message",
    cancelEdit: "Cancel editing",
    timeline: "Messages in #general",
    jump: (count: number) => (count === 0 ? "Jump to newest" : `${count} new messages`),
    older: { loading: "Loading older messages", failed: "Couldn't load older messages", retry: "Retry" },
    newDivider: "New messages",
  },
  tr: {
    sent: "G\u00f6nderildi",
    delivered: "Teslim edildi",
    deliveredDescription: "Ba\u015fka bir ki\u015finin cihaz\u0131na teslim edildi",
    edited: "d\u00fczenlendi",
    deleted: "Mesaj silindi",
    pending: "Bu mesaja sahip bir e\u015f bekleniyor",
    malformed: "Bu mesaj okunamad\u0131",
    send: "G\u00f6nder",
    saveEdit: "D\u00fczenlemeyi kaydet",
    sending: "G\u00f6nderiliyor...",
    confirmed: "G\u00f6nderildi",
    retry: "Yeniden dene",
    attach: "Dosya ekle",
    placeholder: "#genel kanal\u0131na mesaj",
    inputLabel: "#genel kanal\u0131na mesaj",
    readOnly: "Bu kanal\u0131 okuyabilirsin ama yazamazs\u0131n.",
    editing: "Mesaj d\u00fczenleniyor",
    cancelEdit: "D\u00fczenlemeyi iptal et",
    timeline: "#genel kanal\u0131ndaki mesajlar",
    jump: (count: number) => (count === 0 ? "En yeniye git" : `${count} yeni mesaj`),
    older: { loading: "Eski mesajlar y\u00fckleniyor", failed: "Eski mesajlar y\u00fcklenemedi", retry: "Yeniden dene" },
    newDivider: "Yeni mesajlar",
  },
} as const;

type Locale = keyof typeof COPY;
const LOCALES: Locale[] = ["en", "tr"];

function render(node: ReactElement): string {
  return renderToStaticMarkup(node);
}

/** Every element with this scope and part. */
function parts(html: string, scope: string, part: string): MarkupNode[] {
  const found: MarkupNode[] = [];
  const visit = (node: MarkupNode) => {
    if (node.attrs["data-scope"] === scope && node.attrs["data-part"] === part) found.push(node);
    for (const child of node.children) visit(child);
  };
  visit(parseMarkup(html));
  return found;
}

function part(html: string, scope: string, name: string): MarkupNode {
  const [first] = parts(html, scope, name);
  expect(first, `${scope}/${name}`).toBeDefined();
  return first;
}

function text(node: MarkupNode): string {
  if (node.tag === "#text") return node.text ?? "";
  return node.children.map(text).join("");
}

describe.each(LOCALES)("HubDeliveryTick (%s)", (locale) => {
  const copy = COPY[locale];

  it("renders every state in its fixed box with a catalog name", () => {
    for (const state of DELIVERY_TICK_STATES) {
      const html = render(<HubDeliveryTick state={state} label={copy.sent} />);
      const root = part(html, "delivery-tick", "root");
      expect(root.attrs["data-state"]).toBe(state);
      expect(byRole(html, "img", copy.sent)).not.toBeNull();
      expect(hasPart(html, "delivery-tick", "box")).toBe(true);
      expect(hasPart(html, "delivery-tick", "dot")).toBe(state === "queued" || state === "degraded");
      expect(root.attrs["data-changed"]).toBeUndefined();
    }
  });

  it("links the description, never a read claim", () => {
    const html = render(
      <HubDeliveryTick state="delivered" label={copy.delivered} description={copy.deliveredDescription} />,
    );
    const root = part(html, "delivery-tick", "root");
    const description = part(html, "delivery-tick", "description");
    expect(root.attrs["aria-describedby"]).toBe(description.attrs.id);
    expect(text(description)).toBe(copy.deliveredDescription);
  });
});

describe.each(LOCALES)("HubMessageRow (%s)", (locale) => {
  const copy = COPY[locale];
  const kinds: Array<[MessageRowContent, string]> = [
    [{ kind: "available", text: "Merhaba, d\u00fcnya!\nIkinci sat\u0131r" }, "body"],
    [{ kind: "keyPending", label: copy.pending }, "status"],
    [{ kind: "contentPending", label: copy.pending }, "status"],
    [{ kind: "deleted", label: copy.deleted }, "status"],
    [{ kind: "malformed", label: copy.malformed }, "status"],
  ];

  it("renders every content kind as a focusable article", () => {
    for (const [content, bodyPart] of kinds) {
      const html = render(<HubMessageRow messageKey="m1" content={content} own={false} />);
      const row = part(html, "message-row", "row");
      expect(row.tag).toBe("article");
      expect(row.attrs.tabindex).toBe("0");
      expect(row.attrs["data-key"]).toBe("m1");
      expect(row.attrs["data-kind"]).toBe(content.kind);
      expect(hasPart(html, "message-row", bodyPart)).toBe(true);
    }
  });

  it("keeps the body selectable plain text, its paragraph in its own direction", () => {
    const html = render(
      <HubMessageRow messageKey="m1" content={{ kind: "available", text: "<b>not markup</b>" }} own />,
    );
    const body = part(html, "message-row", "body");
    expect(body.attrs["data-selectable"]).toBe("");
    expect(part(html, "message-markup", "paragraph").attrs.dir).toBe("auto");
    expect(text(body)).toBe("<b>not markup</b>");
  });

  it("draws the owner's body, given what follows its last line", () => {
    const html = render(
      <HubMessageRow
        messageKey="m1"
        content={{
          kind: "available",
          text: "hi there",
          body: (trailing) => (
            <p data-scope="probe" data-part="own-body">
              rich
              {trailing}
            </p>
          ),
        }}
        own={false}
        edited={copy.edited}
      />,
    );
    const body = part(html, "message-row", "body");
    expect(text(part(html, "probe", "own-body"))).toBe(`rich ${copy.edited}`);
    expect(hasPart(html, "message-markup", "paragraph")).toBe(false);
    expect(text(body)).not.toContain("hi there");
  });

  it("puts cards under the text, the reply line above it, and marks a mention", () => {
    const html = render(
      <HubMessageRow
        messageKey="m1"
        content={{ kind: "available", text: "look", embeds: <i data-scope="probe" data-part="card" /> }}
        reply={<i data-scope="probe" data-part="quote" />}
        mentioned
        own={false}
      />,
    );
    const main = part(html, "message-row", "main");
    expect(main.children.map((child) => child.attrs["data-part"])).toEqual(["quote", "body", "embeds"]);
    expect(part(html, "message-row", "row").attrs["data-mentioned"]).toBe("");
    expect(part(html, "message-row", "embeds").children[0]?.attrs["data-part"]).toBe("card");
  });

  it("shows cards alone for a message that has no text of its own, and never as an empty message", () => {
    const html = render(
      <HubMessageRow
        messageKey="m1"
        content={{
          kind: "available",
          text: null,
          embeds: <i data-scope="probe" data-part="card" />,
          emptyLabel: "Empty",
        }}
        own={false}
      />,
    );
    expect(hasPart(html, "message-row", "body")).toBe(false);
    expect(hasPart(html, "message-row", "embeds")).toBe(true);
    expect(hasPart(html, "message-row", "status")).toBe(false);
    expect(part(html, "message-row", "row").attrs["data-mentioned"]).toBeUndefined();
  });

  it("keeps the attachment-only edited marker with the cards and the tick in its own column", () => {
    const html = render(
      <HubMessageRow messageKey="m1" own edited={copy.edited}
        content={{ kind: "available", text: null, attachments: <i data-scope="probe" data-part="file" /> }}
        tick={<HubDeliveryTick state="delivered" label={copy.delivered} />} />,
    );
    const attachments = part(html, "message-row", "attachments");
    expect(attachments.children.map((child) => child.attrs["data-part"])).toEqual(["file"]);
    expect(part(html, "message-row", "edited").parent?.attrs["data-part"]).toBe("main");
    expect(part(html, "message-row", "tick").parent?.attrs["data-part"]).toBe("row");
    expect(hasPart(html, "message-row", "attachment-meta")).toBe(false);
    expect(hasPart(html, "message-row", "meta")).toBe(false);
    expect(hasPart(html, "message-row", "body")).toBe(false);
  });

  // The tick never rides the text or the files: it is the row's own column beside the main
  // column, so it adds no line under the body and cannot wrap.
  it("puts a text message's delivery tick in the row's tick column, after the main column", () => {
    const html = render(
      <HubMessageRow messageKey="m1" own content={{ kind: "available", text: "hello" }}
        tick={<HubDeliveryTick state="delivered" label={copy.delivered} />} />,
    );
    const row = part(html, "message-row", "row");
    expect(row.children.map((child) => child.attrs["data-part"])).toEqual(["gutter", "main", "tick"]);
    expect(byRole(html, "img", copy.delivered)).not.toBeNull();
    const ancestorParts: Array<string | undefined> = [];
    for (let node = part(html, "delivery-tick", "root").parent; node !== null; node = node.parent) {
      ancestorParts.push(node.attrs["data-part"]);
    }
    expect(ancestorParts[0]).toBe("tick");
    expect(ancestorParts).not.toContain("main");
    expect(part(html, "message-row", "main").children.map((child) => child.attrs["data-part"])).toEqual(["body"]);
    expect(hasPart(html, "message-row", "meta")).toBe(false);
  });

  it("keeps the tick out of a message with text and files, the edited marker on the text", () => {
    const html = render(
      <HubMessageRow messageKey="m1" own edited={copy.edited}
        content={{ kind: "available", text: "hello", attachments: <i data-scope="probe" data-part="file" /> }}
        tick={<HubDeliveryTick state="delivered" label={copy.delivered} />} />,
    );
    const attachments = part(html, "message-row", "attachments");
    expect(attachments.attrs["data-inline-meta"]).toBeUndefined();
    expect(attachments.children.map((child) => child.attrs["data-part"])).toEqual(["file"]);
    expect(part(html, "message-row", "edited").parent?.attrs["data-part"]).toBe("paragraph");
    expect(part(html, "message-row", "tick").parent?.attrs["data-part"]).toBe("row");
  });

  it("marks own, editing and highlighted rows, the edited marker, no tick while editing", () => {
    const html = render(
      <HubMessageRow
        messageKey="m1"
        content={{ kind: "available", text: "hi" }}
        own
        editing
        highlighted
        edited={copy.edited}
        tick={<HubDeliveryTick state="sent" label={copy.sent} />}
        toolbar={<button type="button">x</button>}
      />,
    );
    const row = part(html, "message-row", "row");
    expect(row.attrs["data-own"]).toBe("");
    expect(row.attrs["data-editing"]).toBe("");
    expect(row.attrs["data-highlighted"]).toBe("");
    const edited = part(html, "message-row", "edited");
    expect(edited.tag).toBe("bdi");
    expect(text(edited)).toBe(copy.edited);
    expect(hasPart(html, "message-row", "toolbar")).toBe(true);
    expect(byRole(html, "img", copy.sent)).toBeNull();
  });

  it("reserves the gutter even when empty", () => {
    const html = render(<HubMessageRow messageKey="m1" content={{ kind: "deleted", label: copy.deleted }} own={false} />);
    expect(hasPart(html, "message-row", "gutter")).toBe(true);
    expect(hasPart(html, "message-row", "meta")).toBe(false);
    expect(hasPart(html, "message-row", "toolbar")).toBe(false);
  });
});

describe("HubMessageGroup", () => {
  it("names the group by its header and marks the author as user text", () => {
    const html = render(
      <HubMessageGroup
        author={{ name: "\u015eule", seed: "acct-1", roleLabel: "Moderat\u00f6r" }}
        time={{ label: "14:05", dateTime: "2026-09-25T14:05:00.000Z" }}
      >
        <HubMessageRow messageKey="m1" content={{ kind: "available", text: "hi" }} own={false} />
      </HubMessageGroup>,
    );
    const group = byRole(html, "group");
    expect(group).not.toBeNull();
    const header = part(html, "message-group", "header");
    expect(group?.attrs["aria-labelledby"]).toBe(header.attrs.id);
    expect(part(html, "message-group", "author").attrs["data-user-text"]).toBe("");
    expect(text(part(html, "message-group", "role"))).toBe("Moderat\u00f6r");
    expect(part(html, "message-group", "time").attrs.dateTime).toBe("2026-09-25T14:05:00.000Z");
    expect(hasPart(html, "message-group", "avatar")).toBe(true);
    expect(part(html, "avatar", "root").attrs["aria-hidden"]).toBe("true");
  });

  it("makes the author's name and avatar profile buttons when a profile can open", () => {
    const html = render(
      <HubMessageGroup
        author={{ name: "Ada", seed: "acct-2" }}
        time={{ label: "9:00", dateTime: "x" }}
        onOpenAuthor={() => undefined}
      >
        {null}
      </HubMessageGroup>,
    );
    expect(byRole(html, "button", "Ada")).not.toBeNull();
    expect(part(html, "message-group", "author-open").tag).toBe("button");
    expect(part(html, "message-group", "author-open").attrs["aria-hidden"]).toBe("true");
  });

  it("shows the author's picture when there is one", () => {
    const html = render(
      <HubMessageGroup author={{ name: "Ada", seed: "acct-2", image: "blob:ada" }} time={{ label: "9:00", dateTime: "x" }}>
        {null}
      </HubMessageGroup>,
    );
    expect(part(html, "avatar", "image").attrs.src).toBe("blob:ada");
  });

  it("draws the author's name in a colour the caller made readable, and only then", () => {
    const time = { label: "9:00", dateTime: "x" };
    const coloured = render(
      <HubMessageGroup author={{ name: "Ada", seed: "acct-2", color: "#3498db" }} time={time}>
        {null}
      </HubMessageGroup>,
    );
    expect(part(coloured, "message-group", "author").attrs.style).toBe("color:#3498db");
    for (const color of [undefined, null]) {
      const plain = render(
        <HubMessageGroup author={{ name: "Ada", seed: "acct-2", color }} time={time}>
          {null}
        </HubMessageGroup>,
      );
      expect(part(plain, "message-group", "author").attrs.style).toBeUndefined();
    }
  });

  it("puts the author's badge right after the name, before the role label and the time", () => {
    const html = render(
      <HubMessageGroup
        author={{
          name: "Ada",
          seed: "acct-2",
          roleLabel: "Crew",
          badge: <span data-testid="badge" role="img" aria-label="Crew" />,
        }}
        time={{ label: "9:00", dateTime: "x" }}
      >
        {null}
      </HubMessageGroup>,
    );
    const badge = html.indexOf('data-testid="badge"');
    expect(badge).toBeGreaterThan(html.indexOf('data-part="author"'));
    expect(badge).toBeLessThan(html.indexOf('data-part="role"'));
    expect(badge).toBeLessThan(html.indexOf('data-part="time"'));
  });

  it("names each row by its author and time and describes it by its content and tick", () => {
    const html = render(
      <HubMessageGroup author={{ name: "Ada", seed: "acct-2", roleLabel: "Crew" }} time={{ label: "14:05", dateTime: "a" }}>
        <HubMessageRow messageKey="m1" content={{ kind: "available", text: "First" }} own={false} />
        <HubMessageRow
          messageKey="m2"
          content={{ kind: "available", text: "Second" }}
          own
          edited="edited"
          time={{ label: "14:07", dateTime: "b" }}
          tick={<HubDeliveryTick state="delivered" label="Delivered" description="Delivered to a device of another person" />}
        />
        <HubMessageRow messageKey="m3" content={{ kind: "deleted", label: "Message deleted" }} own={false} time={{ label: "14:08", dateTime: "c" }} />
      </HubMessageGroup>,
    );
    const root = parseMarkup(html);
    const rows: MarkupNode[] = [];
    const visit = (node: MarkupNode) => {
      if (node.tag === "article") rows.push(node);
      node.children.forEach(visit);
    };
    visit(root);
    // The first row borrows the group's time; a continuation row uses its own.
    expect(rows.map((row) => accessibleNameOf(row, root))).toEqual(["Ada 14:05", "Ada 14:07", "Ada 14:08"]);
    // The description is the content, the tick's name on its last line included, as the browser
    // computes it.
    expect(rows.map((row) => accessibleDescriptionOf(row, root))).toEqual([
      "First",
      "Second edited Delivered",
      "Message deleted",
    ]);
    // The tick keeps its own description.
    expect(describedBy(html, "img", "Delivered")).toBe("Delivered to a device of another person");
  });

  it("omits the role label until roles are loaded", () => {
    const html = render(
      <HubMessageGroup author={{ name: "Ada", seed: "acct-2" }} time={{ label: "9:00", dateTime: "x" }}>
        {null}
      </HubMessageGroup>,
    );
    expect(hasPart(html, "message-group", "role")).toBe(false);
  });
});

describe("HubAttachmentCard", () => {
  it.each(["en", "tr"] as const)("keeps %s feedback whole for live status and hover without hiding safety/action content", (locale) => {
    const note = locale === "en"
      ? "This file is unavailable from connected Space members right now."
      : "Dosya şu an bağlı Space üyelerinden indirilemiyor.";
    const label = locale === "en" ? "Save" : "Kaydet";
    for (const fullName of [false, true]) {
      const html = render(<HubAttachmentCard name="very-long-report-final.pdf" fullName={fullName} mediaType="application/pdf" meta="4.2 MB"
        state="unavailable" action={<button>{label}</button>} message={{tone:"danger",text:note}}
        messageContent={<span aria-label="File safety warning">File safety warning</span>}/>);
      const status = part(html,"attachment-card","message");
      expect(status.attrs.role).toBe("status");expect(status.attrs["data-tone"]).toBe("danger");
      expect(text(status)).toContain(note);expect(text(status)).toContain("File safety warning");
      const detail = status.children.find(node=>node.attrs["data-part"]==="message-text");
      expect(detail).toBeDefined();expect(detail===undefined?null:text(detail)).toBe(note);
      expect(detail?.attrs.title).toBeUndefined();
      expect(byRole(html,"button",label)).not.toBeNull();
      expect(part(html,"attachment-card","root").attrs["data-state"]).toBe("unavailable");
    }
  });
  it("keeps a shortened received filename's complete disclosed name and extension accessible", () => {
    const name="long-report\u202efinal.pdf";
    const disclosed="long-report[U+202E]final.pdf";
    const html=render(<HubAttachmentCard name={name} fullName mediaType="application/pdf" meta="4.2 MB" state="available" action={<button>Save</button>}/>);
    const heading=part(html,"attachment-card","name");
    expect(heading.attrs.title).toBeUndefined();
    expect(text(heading)).toBe(disclosed);
    expect(part(html,"attachment-card","name-end").children.map(text).join("")).toContain(".pdf");
    expect(part(html,"attachment-card","root").attrs["aria-label"]).toBe(disclosed);
  });
  const states: AttachmentCardState[] = ["available", "downloadable", "transferring", "unavailable"];

  it("renders every state with its action slot and reserved message line", () => {
    for (const state of states) {
      const html = render(
        <HubAttachmentCard
          name="report-final.pdf"
          mediaType="application/pdf"
          meta="4.2 MB"
          state={state}
          action={<button type="button">Save</button>}
        />,
      );
      expect(part(html, "attachment-card", "root").attrs["data-state"]).toBe(state);
      expect(hasPart(html, "attachment-card", "action")).toBe(true);
      expect(hasPart(html, "attachment-card", "message")).toBe(true);
      expect(hasPart(html, "attachment-card", "progress")).toBe(false);
    }
  });

  it("isolates the name's halves and shows progress and notes", () => {
    const html = render(
      <HubAttachmentCard
        name={"invoice\u202efdp.exe"}
        mediaType="application/octet-stream"
        meta="1 KB"
        state="transferring"
        action={null}
        progress={0.4}
        message={{ tone: "danger", text: "Couldn't save" }}
      />,
    );
    const name = part(html, "attachment-card", "name");
    expect(name.attrs.dir).toBe("auto");
    expect(text(name)).not.toContain("\u202e");
    expect(text(part(html, "attachment-card", "name-end")).endsWith("fdp.exe")).toBe(true);
    expect(hasPart(html, "attachment-card", "progress")).toBe(true);
    expect(part(html, "attachment-card", "message").attrs["data-tone"]).toBe("danger");
  });

  it("splits names so the extension always shows", () => {
    expect(splitFileName("very-long-report-final-v2.pdf")).toEqual({ start: "very-long-report-fi", end: "nal-v2.pdf" });
    expect(splitFileName("short.txt")).toEqual({ start: "short.txt", end: "" });
    expect(splitFileName("a\u202eb\u2066c.txt")).toEqual({ start: "abc.txt", end: "" });
    expect(splitFileName("README-without-extension")).toEqual({ start: "README-without-ext", end: "ension" });
    expect(splitFileName("archive.tar.backup-2026")).toEqual({ start: "archive.tar.backu", end: "p-2026" });
  });

  it("never splits a user-perceived character", () => {
    // A decomposed (NFD) name: the combining acute stays with its base letter.
    const nfd = splitFileName("Me\u0301moire-du-projet.pdf");
    expect(nfd.end.startsWith("\u0301")).toBe(false);
    expect(nfd.start + nfd.end).toBe("Me\u0301moire-du-projet.pdf");
    const cut = splitFileName("XMe\u0301moire.pdf");
    expect(cut).toEqual({ start: "XM", end: "e\u0301moire.pdf" });
    // A family emoji (a ZWJ sequence) across the cut stays whole.
    const family = "\u{1F468}\u200d\u{1F469}\u200d\u{1F467}";
    // By code points the cut would fall inside the sequence; by graphemes it falls before it.
    expect(splitFileName(`abc${family}defgh.zip`)).toEqual({ start: "abc", end: `${family}defgh.zip` });
  });

  it("shows the tray's and the viewer's glyph: by media type, then by extension", () => {
    const cases: readonly (readonly [name: string, mediaType: string, icon: FileIcon])[] = [
      ["photo.png", "image/png", "image"],
      ["IMG_0042", "IMAGE/JPEG", "image"],
      // A sender's app names few types; a file sent as octet-stream is known by its name.
      ["photo.png", "application/octet-stream", "image"],
      ["take.mp4", "application/octet-stream", "video"],
      ["song.flac", "", "audio"],
      ["main.rs", "application/octet-stream", "code"],
      ["notes.txt", "text/plain", "text"],
      ["report.pdf", "application/pdf", "document"],
      ["bundle.tar.gz", "application/gzip", "archive"],
      ["mystery.bin", "application/x-unknown", "file"],
    ];
    for (const [name, mediaType, icon] of cases) {
      const html = render(
        <HubAttachmentCard
          name={name}
          mediaType={mediaType}
          meta="1 KB"
          state="available"
          action={null}
        />,
      );
      expect(html, `${name} (${mediaType})`).toContain(render(<FileTypeIcon icon={icon} />));
    }
    const glyphs = new Set(cases.map(([, , icon]) => render(<FileTypeIcon icon={icon} />)));
    expect(glyphs.size).toBe(new Set(cases.map(([, , icon]) => icon)).size);
  });
});

describe.each(LOCALES)("HubComposer (%s)", (locale) => {
  const copy = COPY[locale];
  const props = (overrides: Partial<HubComposerProps>): HubComposerProps => ({
    value: "",
    onValueChange: () => undefined,
    onSubmit: () => undefined,
    sendState: "idle",
    readOnly: false,
    feedback: null,
    placeholder: copy.placeholder,
    label: copy.inputLabel,
    labels: {
      send: copy.send,
      saveEdit: copy.saveEdit,
      sending: copy.sending,
      sent: copy.confirmed,
      retry: copy.retry,
      attach: copy.attach,
      counter: (value, max) => `${value.toLocaleString(locale)} / ${max.toLocaleString(locale)}`,
    },
    ...overrides,
  });

  it("keeps the empty send control focusable but inactive", () => {
    const html = render(<HubComposer {...props({})} />);
    const send = byRole(html, "button", copy.send);
    expect(send?.attrs["aria-disabled"]).toBe("true");
    expect(send?.attrs["data-phase"]).toBe("empty");
    expect(send?.attrs.disabled).toBeUndefined();
    expect(byRole(html, "textbox", copy.inputLabel)?.attrs.placeholder).toBe(copy.placeholder);
    expect(part(html, "composer", "root").tag).toBe("form");
  });

  it("is ready with text", () => {
    const html = render(<HubComposer {...props({ value: "hi" })} />);
    const send = byRole(html, "button", copy.send);
    expect(send?.attrs["aria-disabled"]).toBeUndefined();
    expect(send?.attrs["data-phase"]).toBe("ready");
  });

  it("goes busy while sending, and the input stays writable (nothing typed meanwhile is lost)", () => {
    const html = render(<HubComposer {...props({ value: "hi", sendState: "sending" })} />);
    expect(part(html, "composer", "root").attrs["aria-busy"]).toBe("true");
    const input = byRole(html, "textbox", copy.inputLabel);
    expect(input?.attrs.readOnly).toBeUndefined();
    expect(input?.attrs["aria-readonly"]).toBeUndefined();
    expect(input?.attrs.disabled).toBeUndefined();
    expect(byRole(html, "button", copy.sending)?.attrs["data-phase"]).toBe("sending");
  });

  it("shows failed with Retry", () => {
    const html = render(
      <HubComposer {...props({ value: "hi", sendState: "failed", feedback: { tone: "danger", text: copy.retry } })} />,
    );
    expect(byRole(html, "button", copy.retry)?.attrs["data-phase"]).toBe("failed");
    expect(part(html, "composer", "feedback").attrs["data-tone"]).toBe("danger");
  });

  it("shows a locked composer as a notice in the field's place, with no focusable input", () => {
    const html = render(<HubComposer {...props({ readOnly: true, feedback: { tone: "neutral", text: copy.readOnly } })} />);
    expect(part(html, "composer", "feedback").attrs["data-state"]).toBe("closed");
    expect(text(part(html, "composer", "locked"))).toBe(copy.readOnly);
    expect(byRole(html, "textbox", copy.inputLabel)).toBeNull();
  });

  it("opens the edit strip and renames the send control", () => {
    const html = render(
      <HubComposer
        {...props({
          value: "fixed text",
          context: { title: copy.editing, excerpt: "old text", cancelLabel: copy.cancelEdit, onCancel: () => undefined },
        })}
      />,
    );
    expect(part(html, "composer", "context").attrs["data-state"]).toBe("open");
    expect(text(part(html, "composer", "context-title"))).toBe(copy.editing);
    expect(byRole(html, "button", copy.saveEdit)?.attrs["data-mode"]).toBe("edit");
    expect(byRole(html, "button", copy.cancelEdit)).not.toBeNull();
  });

  it("keeps the edit strip closed and hidden without a context", () => {
    const html = render(<HubComposer {...props({})} />);
    expect(part(html, "composer", "context").attrs["data-state"]).toBe("closed");
    expect(part(html, "composer", "context").attrs["aria-hidden"]).toBe("true");
  });

  it("shows the counter in the reserved footer from 3,600 characters", () => {
    const quiet = render(<HubComposer {...props({ value: "x".repeat(3_599), maxLength: 4_000, counter: { showFrom: 3_600 } })} />);
    expect(part(quiet, "composer", "counter").attrs["data-visible"]).toBeUndefined();
    expect(hasPart(quiet, "composer", "footer")).toBe(true);

    const html = render(<HubComposer {...props({ value: "x".repeat(3_712), maxLength: 4_000, counter: { showFrom: 3_600 } })} />);
    const counter = part(html, "composer", "counter");
    expect(counter.attrs["data-visible"]).toBe("");
    expect(text(counter)).toBe(`${(3_712).toLocaleString(locale)} / ${(4_000).toLocaleString(locale)}`);
    expect(byRole(html, "textbox", copy.inputLabel)?.attrs.maxLength).toBeUndefined();
  });

  it("counts bytes without a character limit on the input", () => {
    const html = render(<HubComposer {...props({ value: "\u011f\u011f", maxLength: 3, counter: { bytes: true } })} />);
    const counter = part(html, "composer", "counter");
    expect(counter.attrs["data-invalid"]).toBe("");
    expect(byRole(html, "textbox", copy.inputLabel)?.attrs.maxLength).toBeUndefined();
    expect(byRole(html, "button", copy.send)?.attrs["aria-disabled"]).toBe("true");
  });

  it("limits characters without a counter rule, and counts without a counter label", () => {
    const limited = render(<HubComposer {...props({ value: "hi", maxLength: 50 })} />);
    expect(byRole(limited, "textbox", copy.inputLabel)?.attrs.maxLength).toBe("50");
    const html = render(
      <HubComposer
        {...props({ value: "x".repeat(12), maxLength: 10, counter: { showFrom: 5 }, labels: { ...props({}).labels, counter: undefined } })}
      />,
    );
    expect(text(part(html, "composer", "counter"))).toMatch(/^12 \/ 10$/u);
  });

  it("offers attaching only with a handler", () => {
    expect(byRole(render(<HubComposer {...props({})} />), "button", copy.attach)).toBeNull();
    expect(byRole(render(<HubComposer {...props({ onAttach: () => undefined })} />), "button", copy.attach)).not.toBeNull();
  });
});

interface Group {
  key: string;
  author: string;
  day: string;
  messages: string[];
}

function groups(count: number, perGroup = 1): Group[] {
  return Array.from({ length: count }, (_, index) => ({
    key: `g${index}`,
    author: index % 2 === 0 ? "ada" : "bo",
    day: index < count / 2 ? "2026-09-24" : "2026-09-25",
    messages: Array.from({ length: perGroup }, (_, row) => `g${index}-m${row}`),
  }));
}

describe.each(LOCALES)("HubTimeline (%s)", (locale) => {
  const copy = COPY[locale];
  const props = (overrides: Partial<HubTimelineProps<Group>>): HubTimelineProps<Group> => ({
    groups: groups(6),
    groupKey: (group) => group.key,
    renderGroup: (group) => <p data-testid={group.key}>{group.messages.join(",")}</p>,
    head: <p>start</p>,
    hasOlder: false,
    olderStatus: "idle",
    onLoadOlder: () => undefined,
    jumpLabel: copy.jump,
    label: copy.timeline,
    olderCopy: copy.older,
    messageCount: (group) => group.messages.length,
    dayOf: (group) => ({ key: group.day, label: group.day }),
    ...overrides,
  });

  it("renders a named list of groups under the head", () => {
    const html = render(<HubTimeline {...props({})} />);
    expect(byRole(html, "list", copy.timeline)).not.toBeNull();
    expect(countRole(html, "listitem")).toBe(6);
    expect(hasPart(html, "timeline", "head")).toBe(true);
    expect(hasPart(html, "timeline", "older")).toBe(false);
    expect(part(html, "timeline", "root").attrs["data-windowed"]).toBeUndefined();
  });

  it("opens a date divider on every new day", () => {
    const html = render(<HubTimeline {...props({})} />);
    const dividers = parts(html, "timeline", "date-divider");
    expect(dividers.map((divider) => divider.attrs["aria-label"])).toEqual(["2026-09-24", "2026-09-25"]);
  });

  it("puts the new-messages divider above its group", () => {
    const html = render(
      <HubTimeline {...props({ newDividerKey: "g4", newDivider: { label: copy.newDivider, read: false } })} />,
    );
    const divider = part(html, "timeline", "new-divider");
    expect(divider.attrs["aria-label"]).toBe(copy.newDivider);
    expect(divider.attrs["data-read"]).toBeUndefined();
    expect(divider.parent?.attrs["data-key"]).toBe("g4");
  });

  it("reserves the older band while pages remain, with Retry after an error", () => {
    const loading = render(<HubTimeline {...props({ hasOlder: true, olderStatus: "loading" })} />);
    const band = part(loading, "timeline", "older");
    expect(band.attrs["data-state"]).toBe("loading");
    expect(band.attrs["aria-busy"]).toBe("true");
    expect(hasPart(loading, "timeline", "head")).toBe(false);
    expect(text(part(loading, "timeline", "older-loading"))).toBe(copy.older.loading);

    const failed = render(<HubTimeline {...props({ hasOlder: true, olderStatus: "error" })} />);
    expect(text(part(failed, "timeline", "older-error"))).toContain(copy.older.failed);
    expect(byRole(failed, "button", copy.older.retry)).not.toBeNull();
  });

  it("keeps the jump pill closed and inert until the reader scrolls away", () => {
    const html = render(<HubTimeline {...props({})} />);
    const jump = part(html, "timeline", "jump");
    expect(jump.attrs["data-state"]).toBe("closed");
    expect(jump.attrs.inert).toBeDefined();
    expect(text(jump)).toBe(copy.jump(0));
  });

  it("windows above 100 messages", () => {
    const html = render(<HubTimeline {...props({ groups: groups(120, 4) })} />);
    expect(part(html, "timeline", "root").attrs["data-windowed"]).toBe("");
  });
});

// Decision 2026-12-04: a history's start is one quiet divider line, the name kept as user text even
// where the language puts it mid-sentence.
describe("TimelineStartDivider", () => {
  it("draws one separator line with the name isolated inside the phrase", async () => {
    const { TimelineStartDivider } = await import("./timeline/TimelineParts");
    const html = renderToStaticMarkup(
      <TimelineStartDivider name="rules" phrase={(name) => `#${name} kanalının başlangıcı`} />,
    );
    expect(html).toContain('role="separator"');
    expect(html).toContain('data-part="date-divider"');
    expect(html).toContain('data-kind="start"');
    expect(html).toContain('aria-label="#rules kanalının başlangıcı"');
    expect(html).toContain('#<bdi data-user-text="">rules</bdi> kanalının başlangıcı');
    const plain = renderToStaticMarkup(
      <TimelineStartDivider name="Aiko" phrase={() => "Start of the conversation on this device"} />,
    );
    expect(plain).not.toContain("Aiko");
    expect(plain).toContain("Start of the conversation on this device");
  });
});
