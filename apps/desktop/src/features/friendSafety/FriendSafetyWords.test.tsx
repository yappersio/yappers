import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { enCatalog } from "../../i18n/catalogs/en";
import { I18nProvider } from "../../i18n/I18nProvider";
import { FriendSafetyWordsContent, VerifiedFriendTag } from "./FriendSafetyWords";
import { friendSafetyKey, friendSafetyStore } from "./friendSafetyStore";

const ACCOUNT = "a".repeat(64);
const FRIEND = "b".repeat(64);
const OWN_WORDS = ["stadium", "meadow", "still", "insect", "flight", "doll"];
const PEER_WORDS = ["object", "box", "express", "clump", "wear", "grocery"];
const text = enCatalog.friendSafety;

/** The static markup escapes text the way React does. */
function inHtml(value: string): string {
  return value
    .replaceAll("&", "&amp;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;")
    .replaceAll("'", "&#x27;")
    .replaceAll('"', "&quot;");
}

function renderContent(
  overrides: Partial<Parameters<typeof FriendSafetyWordsContent>[0]> = {},
  locale: "en" | "tr" = "en",
): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      <FriendSafetyWordsContent
        name="Aiko"
        ownWords={OWN_WORDS}
        peerWords={PEER_WORDS}
        verified={false}
        mismatch={false}
        busy={false}
        failed={false}
        failure={null}
        onMatch={() => undefined}
        onMismatch={() => undefined}
        onRemove={() => undefined}
        onClose={() => undefined}
        {...overrides}
      />
    </I18nProvider>,
  );
}

function renderChip(friend = true, accountId = ACCOUNT): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference="en" systemLanguages={["en"]}>
      <ul>
        <VerifiedFriendTag accountId={accountId} peerAccountId={FRIEND} friend={friend} />
      </ul>
    </I18nProvider>,
  );
}

beforeEach(() => {
  // SSR reads the store's construction snapshot; this specimen supplies its current fixture.
  vi.spyOn(friendSafetyStore, "getInitialState").mockImplementation(friendSafetyStore.getState);
});

afterEach(() => {
  vi.restoreAllMocks();
  friendSafetyStore.setState({ marks: {}, failed: {} });
});

describe("the safety words dialog", () => {
  it("shows both six-word rows, the comparison line and both answers", () => {
    const html = renderContent();
    expect(html.match(/data-part="words"/gu)).toHaveLength(2);
    expect(html.match(/data-part="word"/gu)).toHaveLength(12);
    expect(html).toContain('data-side="own"');
    expect(html).toContain('data-side="peer"');
    expect(html).toContain(inHtml(text.yourWords));
    expect(html).toContain(inHtml(text.friendWords("Aiko")));
    for (const word of [...OWN_WORDS, ...PEER_WORDS]) expect(html).toContain(word);
    expect(html).toContain(inHtml(text.intro("Aiko")));
    expect(html).toContain("Never use this chat");
    expect(html).toContain("if their key changes");
    expect(html).toContain(inHtml(text.match));
    expect(html).toContain(inHtml(text.mismatch));
    expect(html).not.toContain('data-part="warning"');
  });

  it("turns a mismatch into a warning and offers only Close", () => {
    const html = renderContent({ mismatch: true });
    expect(html).toContain('data-part="warning"');
    expect(html).toContain(inHtml(text.mismatchTitle));
    expect(html).toContain(inHtml(text.mismatchBody));
    expect(html).toContain(inHtml(text.close));
    expect(html).not.toContain(inHtml(text.match));
  });

  it("shows the verified note and Remove verification once marked", () => {
    const html = renderContent({ verified: true });
    expect(html).toContain('data-state="verified"');
    expect(html).toContain(inHtml(text.verifiedBody));
    expect(html).toContain(inHtml(text.removeVerification));
    expect(html).not.toContain(inHtml(text.match));
  });

  it("reads the words in English even in Turkish, and translates the rest", () => {
    const html = renderContent({}, "tr");
    expect(html).toContain('lang="en"');
    expect(html).toContain("stadium");
    expect(html).toContain("Senin kelimelerin");
    expect(html).toContain("Aiko kişisinin kelimeleri");
    expect(html).toContain("Aiko ile gerçekten onun cihazı");
    expect(html).toContain("Eşleşmiyor");
  });

  it("says when the local read failed", () => {
    const html = renderContent({ ownWords: null, peerWords: null, failed: true });
    expect(html).toContain(inHtml(text.loadFailed));
    expect(html).not.toContain('data-part="words"');
    expect(html).toContain(inHtml(text.close));
    expect(html).not.toContain(inHtml(text.match));
  });
});

describe("the Verified chip", () => {
  it("shows for a verified friend only", () => {
    friendSafetyStore.setState({
      marks: {
        [friendSafetyKey(ACCOUNT, FRIEND)]: {
          ownWords: OWN_WORDS,
          peerWords: PEER_WORDS,
          verified: true,
        },
      },
      failed: {},
    });
    expect(renderChip()).toContain(inHtml(text.verified));
    expect(renderChip()).toContain('data-kind="verified-friend"');
    expect(renderChip(false)).not.toContain(inHtml(text.verified));
    expect(renderChip(true, "c".repeat(64))).not.toContain(inHtml(text.verified));
  });
});
