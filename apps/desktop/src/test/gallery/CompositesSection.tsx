/**
 * The `gallery-composites` page (hub-rebuild-plan.md 6.3): a 600-message
 * timeline with a working composer, then every state of the message rows,
 * delivery ticks, attachment cards and the composer (including its counter).
 * P1E owns and fills it; P1B's gallery page (`PrimitiveFixture`) renders it
 * for the `gallery-composites` scenario. There is no backend behind a
 * gallery page: the data is static and generated from a fixed seed, like P0's
 * crowd fixture (edits, deletions, pending history, an attachment in
 * transfer, long bidi file names, Turkish and English with emoji and very
 * long words). Non-ASCII text is written as escapes so this file stays ASCII.
 *
 * Motion checks (plan 6.4) drive the timeline through
 * `window.__HUB_COMPOSITES__` in development builds: `arrive()` appends a
 * message from another person (`message-arrival`), `loadOlder()` scrolls to
 * the top and resolves when the next older page has landed
 * (`older-page-load`), and `viewport()` returns the scroller for a fling
 * (`timeline-scroll`).
 */

import { Pencil, RotateCcw, Trash2 } from "lucide-react";
import { useCallback, useEffect, useMemo, useRef, useState, type CSSProperties, type ReactNode } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import { HubAttachmentCard, type AttachmentCardState } from "../../shared/ui/composite/HubAttachmentCard";
import { HubComposer, type ComposerContext, type ComposerSendState, type HubComposerProps } from "../../shared/ui/composite/HubComposer";
import { HubDeliveryTick } from "../../shared/ui/composite/HubDeliveryTick";
import { HubMessageGroup } from "../../shared/ui/composite/HubMessageGroup";
import { HubMessageRow, type MessageRowContent } from "../../shared/ui/composite/HubMessageRow";
import { HubTimeline, type OlderStatus, type TimelineGroupInfo } from "../../shared/ui/composite/HubTimeline";
import {
  DELIVERY_TICK_STATES,
  spaceDeliveryTick,
  type DeliveryTickState,
  type SpaceDelivery,
} from "../../shared/ui/composite/deliveryTickModel";
import { groupMessages, localDayKey, type MessageGroup } from "../../shared/ui/composite/messageGrouping";
import { HubButton, HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubLiveRegion } from "../../shared/ui/primitive/HubLiveRegion";
import type { Locale } from "../../i18n/types";

// ---------------------------------------------------------------------------
// Copy (a gallery page has no catalog of its own; both locales live here).

type GalleryLocale = "en" | "tr";

interface GalleryCopy {
  title: string;
  channel: string;
  timelineLabel: string;
  jump(count: number): string;
  announce(group: MessageGroup<DemoMessage>): string;
  newDivider: string;
  older: { loading: string; failed: string; retry: string };
  channelStart: string;
  edited: string;
  deleted: string;
  pending: string;
  malformed: string;
  empty: string;
  ticks: Record<DeliveryTickState, string>;
  deliveredDescription: string;
  edit: string;
  remove: string;
  retrySend: string;
  save: string;
  download: string;
  waiting: string;
  unavailable: string;
  saveFailed: string;
  composer: HubComposerProps["labels"];
  placeholder: string;
  readOnlyNote: string;
  sendFailed: string;
  editing: string;
  cancelEdit: string;
  editDeleted: string;
  enterHint: string;
  editHint: string;
  controls: { arrive: string; burst: string; jumpOld: string; fill: string; readOnly: string; failNext: string };
  sections: { timeline: string; ticks: string; rows: string; attachments: string; composer: string };
  composerStates: { empty: string; ready: string; sending: string; failed: string; readOnly: string; editing: string; counter: string; bytes: string };
}

const COPY: Record<GalleryLocale, GalleryCopy> = {
  en: {
    title: "Message composites",
    channel: "general",
    timelineLabel: "Messages in #general",
    jump: (count) => (count === 0 ? "Jump to newest" : count === 1 ? "1 new message" : `${count} new messages`),
    announce: announcementOf,
    newDivider: "New messages",
    older: { loading: "Loading older messages", failed: "Couldn't load older messages.", retry: "Retry" },
    channelStart: "This is the beginning of #general.",
    edited: "(edited)",
    deleted: "Message deleted",
    pending: "Waiting for a peer who has this message",
    malformed: "This message couldn't be read",
    empty: "Empty message",
    ticks: {
      sending: "Sending",
      queued: "Queued for delivery",
      sent: "Sent",
      delivered: "Delivered",
      failed: "Not delivered",
      degraded: "Delivery unclear",
    },
    deliveredDescription: "Delivered to a device of another person",
    edit: "Edit message",
    remove: "Delete message",
    retrySend: "Retry sending",
    save: "Save",
    download: "Download",
    waiting: "Waiting for the file",
    unavailable: "Unavailable",
    saveFailed: "Couldn't save the file. Check the folder and try again.",
    composer: {
      send: "Send",
      saveEdit: "Save edit",
      sending: "Sending\u2026",
      sent: "Sent",
      retry: "Retry",
      attach: "Attach files",
      counter: (value, max) => `${value.toLocaleString("en")} / ${max.toLocaleString("en")}`,
    },
    placeholder: "Message #general",
    readOnlyNote: "You can read #announcements but not write in it.",
    sendFailed: "Couldn't send. Check your connection and try again.",
    editing: "Editing message",
    cancelEdit: "Cancel editing",
    editDeleted: "This message was deleted",
    enterHint: "Enter to send, Shift+Enter for a new line",
    editHint: "Esc to cancel, Enter to save",
    controls: {
      arrive: "Message from Aiko",
      burst: "Three quick messages",
      jumpOld: "Jump to an older message",
      fill: "Fill to 3,712 characters",
      readOnly: "Read-only channel",
      failNext: "Fail the next send",
    },
    sections: {
      timeline: "Timeline (600 messages)",
      ticks: "Delivery ticks",
      rows: "Message rows",
      attachments: "Attachment cards",
      composer: "Composer states",
    },
    composerStates: {
      empty: "Empty",
      ready: "Ready",
      sending: "Sending",
      failed: "Send failed",
      readOnly: "Read-only",
      editing: "Editing",
      counter: "Counter from 3,600",
      bytes: "Byte counter (direct messages)",
    },
  },
  tr: {
    title: "Mesaj bile\u015fenleri",
    channel: "genel",
    timelineLabel: "#genel kanal\u0131ndaki mesajlar",
    jump: (count) => (count === 0 ? "En yeni mesaja git" : `${count} yeni mesaj`),
    announce: announcementOf,
    newDivider: "Yeni mesajlar",
    older: { loading: "Eski mesajlar y\u00fckleniyor", failed: "Eski mesajlar y\u00fcklenemedi.", retry: "Yeniden dene" },
    channelStart: "#genel kanal\u0131n\u0131n ba\u015flang\u0131c\u0131.",
    edited: "(d\u00fczenlendi)",
    deleted: "Mesaj silindi",
    pending: "Bu mesaja sahip bir e\u015f bekleniyor",
    malformed: "Bu mesaj okunamad\u0131",
    empty: "Bo\u015f mesaj",
    ticks: {
      sending: "G\u00f6nderiliyor",
      queued: "Teslim i\u00e7in s\u0131rada",
      sent: "G\u00f6nderildi",
      delivered: "Teslim edildi",
      failed: "Teslim edilemedi",
      degraded: "Teslim durumu belirsiz",
    },
    deliveredDescription: "Ba\u015fka bir ki\u015finin cihaz\u0131na teslim edildi",
    edit: "Mesaj\u0131 d\u00fczenle",
    remove: "Mesaj\u0131 sil",
    retrySend: "Yeniden g\u00f6ndermeyi dene",
    save: "Kaydet",
    download: "\u0130ndir",
    waiting: "Dosya bekleniyor",
    unavailable: "Kullan\u0131lam\u0131yor",
    saveFailed: "Dosya kaydedilemedi. Klas\u00f6r\u00fc denetleyip yeniden deneyin.",
    composer: {
      send: "G\u00f6nder",
      saveEdit: "D\u00fczenlemeyi kaydet",
      sending: "G\u00f6nderiliyor\u2026",
      sent: "G\u00f6nderildi",
      retry: "Yeniden dene",
      attach: "Dosya ekle",
      counter: (value, max) => `${value.toLocaleString("tr")} / ${max.toLocaleString("tr")}`,
    },
    placeholder: "#genel kanal\u0131na mesaj yaz",
    readOnlyNote: "#duyurular kanal\u0131n\u0131 okuyabilirsin ama bu kanala yazamazs\u0131n.",
    sendFailed: "G\u00f6nderilemedi. Ba\u011flant\u0131n\u0131 denetleyip yeniden dene.",
    editing: "Mesaj d\u00fczenleniyor",
    cancelEdit: "D\u00fczenlemeyi iptal et",
    editDeleted: "Bu mesaj silindi",
    enterHint: "G\u00f6ndermek i\u00e7in Enter, yeni sat\u0131r i\u00e7in Shift+Enter",
    editHint: "\u0130ptal i\u00e7in Esc, kaydetmek i\u00e7in Enter",
    controls: {
      arrive: "Aiko'dan mesaj",
      burst: "Art arda \u00fc\u00e7 mesaj",
      jumpOld: "Eski bir mesaja git",
      fill: "3.712 karaktere doldur",
      readOnly: "Salt okunur kanal",
      failNext: "Sonraki g\u00f6nderim ba\u015far\u0131s\u0131z olsun",
    },
    sections: {
      timeline: "Zaman ak\u0131\u015f\u0131 (600 mesaj)",
      ticks: "Teslim i\u015faretleri",
      rows: "Mesaj sat\u0131rlar\u0131",
      attachments: "Ek kartlar\u0131",
      composer: "Yazma alan\u0131 durumlar\u0131",
    },
    composerStates: {
      empty: "Bo\u015f",
      ready: "Haz\u0131r",
      sending: "G\u00f6nderiliyor",
      failed: "G\u00f6nderim ba\u015far\u0131s\u0131z",
      readOnly: "Salt okunur",
      editing: "D\u00fczenleniyor",
      counter: "3.600'den itibaren saya\u00e7",
      bytes: "Bayt sayac\u0131 (do\u011frudan mesajlar)",
    },
  },
};

const COPY_BY_LOCALE: Record<Locale, GalleryCopy> = {
  en: COPY.en,
  tr: COPY.tr,
  de: COPY.en,
  es: COPY.en,
  fr: COPY.en,
  "pt-BR": COPY.en,
};

// ---------------------------------------------------------------------------
// Static data, generated from a fixed seed.

interface Person {
  id: string;
  name: string;
  role: string | null;
}

const ME = "acct-deniz";

const PEOPLE: readonly Person[] = [
  { id: ME, name: "Deniz", role: null },
  { id: "acct-aiko", name: "Aiko Tanaka", role: "Crew" },
  { id: "acct-sule", name: "\u015eule Y\u0131ld\u0131r\u0131m", role: "Moderat\u00f6r" },
  { id: "acct-mert", name: "Mert \u00c7elik", role: null },
  { id: "acct-priya", name: "Priya Raman", role: "Crew" },
  { id: "acct-oluwaseun", name: "Oluwaseun Adeyemi-Bakare", role: null },
];

interface DemoAttachment {
  id: string;
  name: string;
  mediaType: string;
  size: string;
  state: AttachmentCardState;
  progress?: number;
}

interface DemoMessage {
  id: string;
  author: string;
  at: number;
  kind: MessageRowContent["kind"];
  text: string | null;
  attachments: DemoAttachment[];
  edited: boolean;
  delivery: SpaceDelivery | null;
}

const TEXTS = [
  "Running a bit late, be there in ten",
  "Birazdan geliyorum, on dakikaya oraday\u0131m",
  "Can everyone see the updated schedule? \u{1F4C5}",
  "G\u00fcncellenen program\u0131 herkes g\u00f6rebiliyor mu?",
  "Thanks for pushing that fix, tests are green now \u{1F389}",
  "D\u00fczeltme i\u00e7in te\u015fekk\u00fcrler, testler ye\u015fil \u015fimdi \u{2705}",
  "Anyone free for a quick sync this afternoon?",
  "\u00d6\u011fleden sonra k\u0131sa bir g\u00f6r\u00fc\u015fme i\u00e7in uygun olan var m\u0131?",
  "Uploading the notes from today's meeting",
  "Bug\u00fcnk\u00fc toplant\u0131n\u0131n notlar\u0131n\u0131 y\u00fckl\u00fcyorum \u{1F4DD}",
  "Istanbul in October is perfect, \u0130stanbul'da ekim ay\u0131 harika \u{1F309}",
  "Let's revisit this once the numbers settle \u{1F4CA}",
];

const LONG_TEXTS = [
  "Muvaffakiyetsizle\u015ftiricile\u015ftiriveremeyebileceklerimizdenmi\u015fsinizcesine is still the longest Turkish word I know",
  "https://example.invalid/a/very/long/path/that/never/wraps/on/its/own/because/it/has/no/spaces/at/all",
];

const MULTILINE = [
  "Packing list:\n- passport\n- adapter\n- the good camera \u{1F4F7}",
  "Plan i\u00e7in:\n1. Bilet\n2. Otel\n3. M\u00fcze kart\u0131",
];

const ATTACHMENTS: readonly DemoAttachment[] = [
  { id: "f1", name: "rapor-2026-eyl\u00fcl-final-v3.pdf", mediaType: "application/pdf", size: "2.4 MB", state: "available" },
  { id: "f2", name: "IMG_20260925_143012.jpg", mediaType: "image/jpeg", size: "3.1 MB", state: "downloadable" },
  { id: "f3", name: "\u0645\u0633\u062a\u0646\u062f \u0627\u0644\u0645\u0634\u0631\u0648\u0639 \u0627\u0644\u0646\u0647\u0627\u0626\u064a.docx", mediaType: "application/msword", size: "184 KB", state: "available" },
  { id: "f4", name: "invoice\u202efdp.exe", mediaType: "application/octet-stream", size: "96 KB", state: "unavailable" },
  {
    id: "f5",
    name: "tokyo-trip-planning-spreadsheet-with-every-booking-reference-and-contact.xlsx",
    mediaType: "application/vnd.ms-excel",
    size: "48 KB",
    state: "downloadable",
  },
  { id: "f6", name: "sunset-timelapse.mp4", mediaType: "video/mp4", size: "212 MB", state: "transferring", progress: 0.42 },
];

/** Deterministic pseudo-random numbers (mulberry32). */
function seeded(seed: number): () => number {
  let state = seed >>> 0;
  return () => {
    state = (state + 0x6d2b79f5) >>> 0;
    let value = state;
    value = Math.imul(value ^ (value >>> 15), value | 1);
    value ^= value + Math.imul(value ^ (value >>> 7), value | 61);
    return ((value ^ (value >>> 14)) >>> 0) / 4_294_967_296;
  };
}

const TOTAL_MESSAGES = 720;
const INITIAL_LOADED = 600;
const PAGE_SIZE = 50;
const NEWEST_AT = new Date(2026, 8, 25, 14, 32).getTime();

function buildMessages(): DemoMessage[] {
  const random = seeded(0x5eed);
  const messages: DemoMessage[] = [];
  let at = NEWEST_AT;
  let author = PEOPLE[1].id;
  for (let index = TOTAL_MESSAGES - 1; index >= 0; index -= 1) {
    if (random() > 0.62) author = PEOPLE[Math.floor(random() * PEOPLE.length)].id;
    const own = author === ME;
    let kind: MessageRowContent["kind"] = "available";
    if (index % 97 === 11) kind = "deleted";
    else if (index % 131 === 7) kind = "keyPending";
    else if (index % 149 === 3) kind = "contentPending";
    else if (index === 400) kind = "malformed";
    const attachments =
      kind === "available" && index % 23 === 5
        ? [ATTACHMENTS[index % ATTACHMENTS.length], ...(index % 2 === 0 ? [ATTACHMENTS[(index + 1) % ATTACHMENTS.length]] : [])]
        : [];
    const text =
      kind !== "available"
        ? null
        : attachments.length > 0 && index % 3 === 0
          ? null
          : index % 41 === 9
            ? LONG_TEXTS[index % LONG_TEXTS.length]
            : index % 29 === 4
              ? MULTILINE[index % MULTILINE.length]
              : TEXTS[Math.floor(random() * TEXTS.length)];
    messages.push({
      id: `m${String(index).padStart(4, "0")}`,
      author,
      at,
      kind,
      text,
      attachments: attachments.map((attachment) => ({ ...attachment, id: `${attachment.id}-${index}` })),
      edited: kind === "available" && index % 17 === 2,
      delivery: own ? (index > TOTAL_MESSAGES - 4 ? "sent" : "delivered") : null,
    });
    at -= random() > 0.9 ? (40 + Math.floor(random() * 180)) * 60_000 : (1 + Math.floor(random() * 5)) * 60_000;
  }
  return messages.reverse();
}

function personOf(id: string): Person {
  return PEOPLE.find((person) => person.id === id) ?? PEOPLE[1];
}

function rowContent(message: DemoMessage, copy: GalleryCopy, attachments: ReactNode): MessageRowContent {
  switch (message.kind) {
    case "available":
      return { kind: "available", text: message.text, attachments, emptyLabel: copy.empty };
    case "keyPending":
    case "contentPending":
      return { kind: message.kind, label: copy.pending };
    case "deleted":
      return { kind: "deleted", label: copy.deleted };
    case "malformed":
    case "needsNewerVersion":
      return { kind: "malformed", label: copy.malformed };
  }
}

// ---------------------------------------------------------------------------
// Small presentational helpers.

const card: CSSProperties = {
  display: "grid",
  gap: "var(--hub-space-3)",
  padding: "var(--hub-space-4)",
  borderRadius: "var(--hub-radius-panel)",
  background: "var(--hub-surface-reading-solid)",
  boxShadow: "var(--hub-shadow-panel)",
};

function Section({ heading, children }: { heading: string; children: ReactNode }) {
  return (
    <section style={{ display: "grid", gap: "var(--hub-space-3)" }}>
      <h3 data-type="section-label" style={{ color: "var(--hub-text-secondary)" }}>
        {heading}
      </h3>
      {children}
    </section>
  );
}

function Labelled({ label, children }: { label: string; children: ReactNode }) {
  return (
    <div style={{ display: "grid", gap: "var(--hub-space-1-5)", alignContent: "start" }}>
      <span data-type="caption" style={{ color: "var(--hub-text-tertiary)" }}>
        {label}
      </span>
      {children}
    </div>
  );
}


// ---------------------------------------------------------------------------
// The page.

interface CompositesHooks {
  arrive(): void;
  loadOlder(): Promise<void>;
  viewport(): HTMLElement | null;
}

declare global {
  interface Window {
    __HUB_COMPOSITES__?: CompositesHooks;
  }
}

const SEND_DELAY_MS = 900;
const DELIVERY_DELAY_MS = 1_600;
const OLDER_DELAY_MS = 700;

export function CompositesSection() {
  const { locale } = useI18n();
  const copy = COPY_BY_LOCALE[locale];
  // A gallery page mounts without the app's layer roots, so it brings its own live region.
  return (
    <HubLiveRegion>
      <div data-composites-gallery="" style={{ display: "grid", gap: "var(--hub-space-8)", padding: "var(--hub-space-6)" }}>
        <h2 data-type="page-title" style={{ color: "var(--hub-text-primary)" }}>
          {copy.title}
        </h2>
        <LiveTimeline copy={copy} locale={locale} />
        <StaticStates copy={copy} />
      </div>
    </HubLiveRegion>
  );
}

function LiveTimeline({ copy, locale }: { copy: GalleryCopy; locale: Locale }) {
  const [messages, setMessages] = useState<DemoMessage[]>(buildMessages);
  const [loadedFrom, setLoadedFrom] = useState(TOTAL_MESSAGES - INITIAL_LOADED);
  const [olderStatus, setOlderStatus] = useState<OlderStatus>("idle");
  const [highlightKey, setHighlightKey] = useState<string | null>(null);
  const [value, setValue] = useState("");
  const [sendState, setSendState] = useState<ComposerSendState>("idle");
  const [feedback, setFeedback] = useState<HubComposerProps["feedback"]>(null);
  const [editingId, setEditingId] = useState<string | null>(null);
  const [readOnly, setReadOnly] = useState(false);
  const [failNext, setFailNext] = useState(false);
  const [newDividerId] = useState(() => `m${String(TOTAL_MESSAGES - 3).padStart(4, "0")}`);
  const stash = useRef("");
  const serial = useRef(0);
  const timers = useRef(new Set<number>());
  const olderWaiters = useRef<Array<() => void>>([]);

  const later = useCallback((callback: () => void, ms: number) => {
    const timer = window.setTimeout(() => {
      timers.current.delete(timer);
      callback();
    }, ms);
    timers.current.add(timer);
  }, []);
  useEffect(() => {
    const pending = timers.current;
    return () => {
      for (const timer of pending) window.clearTimeout(timer);
      pending.clear();
    };
  }, []);

  const timeFormat = useMemo(() => new Intl.DateTimeFormat(locale, { hour: "2-digit", minute: "2-digit" }), [locale]);
  const dayFormat = useMemo(
    () => new Intl.DateTimeFormat(locale, { weekday: "long", day: "numeric", month: "long" }),
    [locale],
  );

  const visible = useMemo(() => messages.slice(loadedFrom), [messages, loadedFrom]);
  const groups = useMemo(
    () =>
      groupMessages(visible, {
        keyOf: (message) => message.id,
        authorOf: (message) => message.author,
        timeOf: (message) => message.at,
        dayOf: localDayKey,
        breakBefore: (message) => message.id === newDividerId,
      }),
    [visible, newDividerId],
  );
  const newDividerKey = groups.find((group) => group.messages.some((message) => message.id === newDividerId))?.key ?? null;

  const append = useCallback((author: string, count: number) => {
    setMessages((current) => {
      const next = [...current];
      for (let index = 0; index < count; index += 1) {
        serial.current += 1;
        const last = next[next.length - 1];
        next.push({
          id: `live-${serial.current}`,
          author,
          at: Math.max(Date.now(), (last?.at ?? 0) + 1_000),
          kind: "available",
          text: TEXTS[serial.current % TEXTS.length],
          attachments: [],
          edited: false,
          delivery: author === ME ? "sent" : null,
        });
      }
      return next;
    });
  }, []);

  const loadOlder = useCallback(() => {
    if (olderStatus === "loading") return;
    setOlderStatus("loading");
    later(() => {
      setLoadedFrom((current) => Math.max(0, current - PAGE_SIZE));
      setOlderStatus("idle");
      const waiters = olderWaiters.current;
      olderWaiters.current = [];
      for (const resolve of waiters) resolve();
    }, OLDER_DELAY_MS);
  }, [later, olderStatus]);

  // Motion-check hooks (development builds only).
  useEffect(() => {
    if (!import.meta.env.DEV) return undefined;
    const viewport = () =>
      document.querySelector<HTMLElement>("[data-composites-gallery] [data-scope='timeline'][data-part='viewport']");
    window.__HUB_COMPOSITES__ = {
      arrive: () => append(PEOPLE[1].id, 1),
      loadOlder: () =>
        new Promise<void>((resolve) => {
          olderWaiters.current.push(resolve);
          const element = viewport();
          if (element !== null) element.scrollTop = 0;
        }),
      viewport,
    };
    return () => {
      delete window.__HUB_COMPOSITES__;
    };
  }, [append]);

  const editing = editingId === null ? null : (messages.find((message) => message.id === editingId) ?? null);

  const beginEdit = useCallback(
    (id: string) => {
      const message = messages.find((item) => item.id === id);
      if (message === undefined || message.kind !== "available") return;
      if (editingId === null) stash.current = value;
      setEditingId(id);
      setValue(message.text ?? "");
    },
    [messages, editingId, value],
  );

  const cancelEdit = useCallback(() => {
    setEditingId(null);
    setValue(stash.current);
    stash.current = "";
  }, []);

  const remove = useCallback((id: string) => {
    setMessages((current) =>
      current.map((message) =>
        message.id === id ? { ...message, kind: "deleted", text: null, attachments: [] } : message,
      ),
    );
  }, []);

  function submit() {
    setSendState("sending");
    setFeedback(null);
    const failing = failNext;
    const text = value.trim();
    const target = editingId;
    later(() => {
      if (failing) {
        setFailNext(false);
        setSendState("failed");
        setFeedback({ tone: "danger", text: copy.sendFailed });
        return;
      }
      setSendState("confirmed");
      if (target !== null) {
        setMessages((current) =>
          current.map((message) => (message.id === target ? { ...message, text, edited: true } : message)),
        );
        setEditingId(null);
        setValue(stash.current);
        stash.current = "";
        return;
      }
      setValue("");
      serial.current += 1;
      const id = `live-${serial.current}`;
      setMessages((current) => [
        ...current,
        {
          id,
          author: ME,
          at: Math.max(Date.now(), (current[current.length - 1]?.at ?? 0) + 1_000),
          kind: "available",
          text,
          attachments: [],
          edited: false,
          delivery: "sent",
        },
      ]);
      later(() => {
        setMessages((current) =>
          current.map((message) => (message.id === id ? { ...message, delivery: "delivered" } : message)),
        );
      }, DELIVERY_DELAY_MS);
    }, SEND_DELAY_MS);
  }

  const editLast = useCallback(() => {
    const last = [...messages].reverse().find((message) => message.author === ME && message.kind === "available");
    if (last !== undefined) beginEdit(last.id);
  }, [messages, beginEdit]);

  const renderGroup = useCallback(
    (group: MessageGroup<DemoMessage>, info: TimelineGroupInfo) => {
      const person = personOf(group.author);
      const own = group.author === ME;
      return (
        <HubMessageGroup
          author={{ name: person.name, seed: person.id, roleLabel: person.role }}
          time={{ label: timeFormat.format(group.startedAtMs), dateTime: new Date(group.startedAtMs).toISOString() }}
          own={own}
        >
          {group.messages.map((message) => {
            const tick = spaceDeliveryTick(message.delivery);
            const attachments =
              message.attachments.length === 0 ? undefined : (
                <>
                  {message.attachments.map((attachment) => (
                    <DemoAttachmentCard key={attachment.id} attachment={attachment} copy={copy} />
                  ))}
                </>
              );
            return (
              <HubMessageRow
                key={message.id}
                messageKey={message.id}
                content={rowContent(message, copy, attachments)}
                own={own}
                edited={message.edited && message.kind === "available" ? copy.edited : undefined}
                editing={message.id === editingId}
                highlighted={info.highlightedKey === message.id}
                time={{ label: timeFormat.format(message.at), dateTime: new Date(message.at).toISOString() }}
                tick={
                  tick === null ? undefined : (
                    <HubDeliveryTick
                      state={tick}
                      label={copy.ticks[tick]}
                      description={tick === "delivered" ? copy.deliveredDescription : undefined}
                    />
                  )
                }
                toolbar={
                  own && message.kind === "available" ? (
                    <>
                      <HubIconButton
                        label={copy.edit}
                        size="sm"
                        icon={<Pencil focusable={false} />}
                        onClick={() => beginEdit(message.id)}
                      />
                      <HubIconButton
                        label={copy.remove}
                        size="sm"
                        tone="danger"
                        icon={<Trash2 focusable={false} />}
                        onClick={() => remove(message.id)}
                      />
                    </>
                  ) : undefined
                }
              />
            );
          })}
        </HubMessageGroup>
      );
    },
    [copy, editingId, timeFormat, beginEdit, remove],
  );

  const context: ComposerContext | null =
    editingId === null
      ? null
      : {
          title: copy.editing,
          excerpt: editing?.text ?? "",
          hint: copy.editHint,
          cancelLabel: copy.cancelEdit,
          onCancel: cancelEdit,
          unavailable: editing === null || editing.kind === "deleted" ? copy.editDeleted : null,
        };

  return (
    <Section heading={copy.sections.timeline}>
      <div style={{ display: "flex", flexWrap: "wrap", gap: "var(--hub-space-2)" }}>
        <HubButton size="sm" onClick={() => append(PEOPLE[1].id, 1)}>
          {copy.controls.arrive}
        </HubButton>
        <HubButton size="sm" onClick={() => append(PEOPLE[2].id, 3)}>
          {copy.controls.burst}
        </HubButton>
        <HubButton size="sm" onClick={() => setHighlightKey(messages[loadedFrom + 40]?.id ?? null)}>
          {copy.controls.jumpOld}
        </HubButton>
        <HubButton size="sm" onClick={() => setValue(fillText(3_712))}>
          {copy.controls.fill}
        </HubButton>
        <HubButton size="sm" pressed={readOnly} onClick={() => setReadOnly((current) => !current)}>
          {copy.controls.readOnly}
        </HubButton>
        <HubButton size="sm" pressed={failNext} onClick={() => setFailNext((current) => !current)}>
          {copy.controls.failNext}
        </HubButton>
      </div>
      <div style={{ ...card, gridTemplateRows: "minmax(0, 1fr) auto", blockSize: "640px", padding: 0 }}>
        <HubTimeline
          groups={groups}
          groupKey={groupKeyOf}
          renderGroup={renderGroup}
          head={<p data-type="channel-title">{copy.channelStart}</p>}
          hasOlder={loadedFrom > 0}
          olderStatus={olderStatus}
          onLoadOlder={loadOlder}
          jumpLabel={copy.jump}
          newDividerKey={newDividerKey}
          newDivider={{ label: copy.newDivider, read: false }}
          label={copy.timelineLabel}
          highlightKey={highlightKey}
          onHighlightEnd={() => setHighlightKey(null)}
          messageCount={messageCountOf}
          messageKeys={messageKeysOf}
          isOwn={isOwnGroup}
          dayOf={(group) => ({ key: localDayKey(group.startedAtMs), label: dayFormat.format(group.startedAtMs) })}
          olderCopy={copy.older}
          announce={copy.announce}
          keepMounted={editingId === null ? undefined : groups.filter((group) => group.messages.some((message) => message.id === editingId)).map(groupKeyOf)}
        />
        <div style={{ padding: "0 var(--hub-space-4) var(--hub-space-2)" }}>
          <HubComposer
            value={value}
            onValueChange={(next) => {
              setValue(next);
              if (sendState === "failed") setFeedback(null);
            }}
            onSubmit={submit}
            sendState={sendState}
            readOnly={readOnly}
            feedback={readOnly ? { tone: "neutral", text: copy.readOnlyNote } : feedback}
            context={context}
            onAttach={() => undefined}
            maxLength={4_000}
            counter={{ showFrom: 3_600 }}
            placeholder={copy.placeholder}
            label={copy.placeholder}
            onEditLast={editLast}
            labels={copy.composer}
            hint={copy.enterHint}
          />
        </div>
      </div>
    </Section>
  );
}

const groupKeyOf = (group: MessageGroup<DemoMessage>) => group.key;
const messageCountOf = (group: MessageGroup<DemoMessage>) => group.messages.length;
const messageKeysOf = (group: MessageGroup<DemoMessage>) => group.messages.map((message) => message.id);
const isOwnGroup = (group: MessageGroup<DemoMessage>) => group.author === ME;

/** The polite live region's words for one arriving group: its author and the newest row's text. */
function announcementOf(group: MessageGroup<DemoMessage>): string {
  const message = group.messages[group.messages.length - 1];
  const body = message?.text?.trim() ?? "";
  return body === "" ? "" : `${personOf(group.author).name}: ${body}`;
}

function fillText(length: number): string {
  const words = "Lorem ipsum dolor sit amet, \u0130stanbul \u015ei\u015fli \u00c7ar\u015f\u0131 \u011f\u00fc\u00f6 ";
  return words.repeat(Math.ceil(length / words.length)).slice(0, length);
}

function DemoAttachmentCard({ attachment, copy }: { attachment: DemoAttachment; copy: GalleryCopy }) {
  const action =
    attachment.state === "available" ? (
      <HubButton size="sm" variant="ghost">
        {copy.save}
      </HubButton>
    ) : attachment.state === "downloadable" ? (
      <HubButton size="sm" variant="ghost">
        {copy.download}
      </HubButton>
    ) : (
      <span data-type="caption" style={{ color: "var(--hub-text-tertiary)" }}>
        {attachment.state === "transferring" ? copy.waiting : copy.unavailable}
      </span>
    );
  return (
    <HubAttachmentCard
      name={attachment.name}
      mediaType={attachment.mediaType}
      meta={attachment.size}
      state={attachment.state}
      action={action}
      progress={attachment.progress ?? null}
    />
  );
}

// ---------------------------------------------------------------------------
// Every state, side by side.

function StaticStates({ copy }: { copy: GalleryCopy }) {
  const base = new Date(2026, 8, 25, 9, 41).getTime();
  const time = { label: "09:41", dateTime: new Date(base).toISOString() };
  const composer = (overrides: Partial<HubComposerProps>): HubComposerProps => ({
    value: "",
    onValueChange: () => undefined,
    onSubmit: () => undefined,
    sendState: "idle",
    readOnly: false,
    feedback: null,
    placeholder: copy.placeholder,
    label: copy.placeholder,
    labels: copy.composer,
    onAttach: () => undefined,
    ...overrides,
  });
  const rows: Array<[string, MessageRowContent, Partial<{ edited: string; editing: boolean; highlighted: boolean; tick: DeliveryTickState }>]> = [
    ["r1", { kind: "available", text: "Merhaba! Hello \u{1F44B}" }, { tick: "delivered" }],
    ["r2", { kind: "available", text: "Edited text, with a marker" }, { edited: copy.edited, tick: "sent" }],
    ["r3", { kind: "available", text: "The message being edited" }, { editing: true }],
    ["r4", { kind: "available", text: "A search result, highlighted" }, { highlighted: true }],
    ["r5", { kind: "keyPending", label: copy.pending }, {}],
    ["r6", { kind: "deleted", label: copy.deleted }, {}],
    ["r7", { kind: "malformed", label: copy.malformed }, {}],
    ["r8", { kind: "available", text: "Direct message that failed" }, { tick: "failed" }],
  ];
  return (
    <>
      <Section heading={copy.sections.ticks}>
        <div style={{ ...card, gridTemplateColumns: "repeat(auto-fill, minmax(180px, 1fr))" }}>
          {DELIVERY_TICK_STATES.map((state) => (
            <div key={state} style={{ display: "flex", alignItems: "center", gap: "var(--hub-space-2)" }}>
              <HubDeliveryTick
                state={state}
                label={copy.ticks[state]}
                description={state === "delivered" ? copy.deliveredDescription : undefined}
              />
              <span data-type="caption" style={{ color: "var(--hub-text-secondary)" }}>
                {copy.ticks[state]}
              </span>
            </div>
          ))}
        </div>
      </Section>
      <Section heading={copy.sections.rows}>
        <div style={{ ...card, paddingInline: 0 }}>
          <HubMessageGroup author={{ name: "\u015eule Y\u0131ld\u0131r\u0131m", seed: "acct-sule", roleLabel: "Moderat\u00f6r" }} time={time}>
            {rows.map(([key, content, state]) => (
              <HubMessageRow
                key={key}
                messageKey={key}
                content={content}
                own={state.tick !== undefined}
                edited={state.edited}
                editing={state.editing}
                highlighted={state.highlighted}
                time={time}
                tick={state.tick === undefined ? undefined : <HubDeliveryTick state={state.tick} label={copy.ticks[state.tick]} />}
                toolbar={
                  state.tick === "failed" ? (
                    <HubIconButton label={copy.retrySend} size="sm" icon={<RotateCcw focusable={false} />} />
                  ) : undefined
                }
              />
            ))}
          </HubMessageGroup>
        </div>
      </Section>
      <Section heading={copy.sections.attachments}>
        <div style={{ ...card, gridTemplateColumns: "repeat(auto-fill, minmax(320px, 1fr))" }}>
          {ATTACHMENTS.map((attachment) => (
            <DemoAttachmentCard key={attachment.id} attachment={attachment} copy={copy} />
          ))}
          <HubAttachmentCard
            name="hotel-confirmation.pdf"
            mediaType="application/pdf"
            meta="88 KB"
            state="available"
            action={<HubButton size="sm" variant="ghost">{copy.save}</HubButton>}
            message={{ tone: "danger", text: copy.saveFailed }}
          />
        </div>
      </Section>
      <Section heading={copy.sections.composer}>
        <div style={{ ...card, gridTemplateColumns: "repeat(auto-fill, minmax(420px, 1fr))", alignItems: "end" }}>
          <Labelled label={copy.composerStates.empty}>
            <HubComposer {...composer({})} />
          </Labelled>
          <Labelled label={copy.composerStates.ready}>
            <HubComposer {...composer({ value: "See you at the station \u{1F689}" })} />
          </Labelled>
          <Labelled label={copy.composerStates.sending}>
            <HubComposer {...composer({ value: "On my way", sendState: "sending" })} />
          </Labelled>
          <Labelled label={copy.composerStates.failed}>
            <HubComposer {...composer({ value: "On my way", sendState: "failed", feedback: { tone: "danger", text: copy.sendFailed } })} />
          </Labelled>
          <Labelled label={copy.composerStates.readOnly}>
            <HubComposer {...composer({ readOnly: true, feedback: { tone: "neutral", text: copy.readOnlyNote } })} />
          </Labelled>
          <Labelled label={copy.composerStates.editing}>
            <HubComposer
              {...composer({
                value: "The message being edited, fixed",
                context: {
                  title: copy.editing,
                  excerpt: "The message being edited",
                  hint: copy.editHint,
                  cancelLabel: copy.cancelEdit,
                  onCancel: () => undefined,
                },
              })}
            />
          </Labelled>
          <Labelled label={copy.composerStates.counter}>
            <HubComposer {...composer({ value: fillText(3_712), maxLength: 4_000, counter: { showFrom: 3_600 } })} />
          </Labelled>
          <Labelled label={copy.composerStates.bytes}>
            <HubComposer
              {...composer({
                value: "G\u00f6r\u00fc\u015f\u00fcr\u00fcz \u{1F44B}",
                maxLength: 4_096,
                counter: { bytes: true },
                labels: { ...copy.composer, counter: (count, max) => `${count} / ${max} B` },
                onAttach: undefined,
              })}
            />
          </Labelled>
        </div>
      </Section>
    </>
  );
}
