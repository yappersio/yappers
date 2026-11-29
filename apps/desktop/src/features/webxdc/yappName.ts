// A Yapp's name as the host shows it (2026-11-29): a name posing as the product ("Yappers",
// "Y4PPERS", "Ｙａｐｐｅｒｓ", Cyrillic look-alikes...) is shown as the neutral "Yapp", on the
// trust card, the permission question, the card, the pane and the reminders, so a Yapp never
// speaks as the app. The host folds names the same way (`webxdc/reminders.rs`
// `poses_as_product`).

export const NEUTRAL_YAPP_NAME = "Yapp";

const LOOK_ALIKES: Readonly<Record<string, string>> = {
  "0": "o", ο: "o", о: "o", ө: "o",
  "1": "l", "|": "l", ı: "l", і: "l", ӏ: "l",
  "3": "e", е: "e", ε: "e", ё: "e",
  "4": "a", "@": "a", а: "a", α: "a",
  "5": "s", $: "s", ѕ: "s",
  р: "p", ρ: "p",
  у: "y", ү: "y", γ: "y", υ: "y",
  с: "c", ϲ: "c",
  г: "r",
};

/** Whether `name` poses as the product, compared on a folded skeleton. */
export function posesAsProduct(name: string): boolean {
  let skeleton = "";
  for (const raw of name.normalize("NFKD").replace(/\p{M}/gu, "")) {
    const code = raw.codePointAt(0)!;
    const ascii = code >= 0xff01 && code <= 0xff5e ? String.fromCodePoint(code - 0xfee0) : raw;
    const lower = ascii.toLowerCase();
    const folded = LOOK_ALIKES[lower] ?? lower;
    if (/^[a-z]$/u.test(folded) && !skeleton.endsWith(folded)) skeleton += folded;
  }
  return skeleton.includes("yapers");
}

/** `name`, or the neutral name when it poses as the product. */
export function shownYappName(name: string): string {
  return posesAsProduct(name) ? NEUTRAL_YAPP_NAME : name;
}
