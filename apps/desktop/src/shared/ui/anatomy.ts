import type { JSX } from "react";

export type AnatomyValue = string | number | boolean | null | undefined;

/** An injective class atom; underscores are escaped so encoded values cannot collide. */
export function encodeAnatomyAtom(value: string | number | boolean): string {
  return String(value).replace(/[^A-Za-z0-9-]/gu, (character) =>
    `_${character.codePointAt(0)!.toString(16)}_`,
  ) || "_";
}

function ownedClass(token: string): boolean {
  return token === "hub-has-scope" || token === "hub-has-part" ||
    token.startsWith("hub-scope-") || token.startsWith("hub-part-");
}

/** Keeps behavior attributes separate from CSS hooks; a forwarded retag replaces only our classes. */
export function anatomyClass(
  scope: AnatomyValue,
  part: AnatomyValue,
  existing?: string | null,
): string {
  const classes = (existing ?? "").split(/\s+/).filter((token) => token && !ownedClass(token));
  if (scope !== null && scope !== undefined) {
    classes.push("hub-has-scope", `hub-scope-${encodeAnatomyAtom(scope)}`);
  }
  if (part !== null && part !== undefined) {
    classes.push("hub-has-part", `hub-part-${encodeAnatomyAtom(part)}`);
  }
  return classes.join(" ");
}

type AnatomyClassProps = {
  className?: string;
  "data-scope"?: AnatomyValue;
  "data-part"?: AnatomyValue;
};

/**
 * Normalize completed DOM props, after the original override order. Keep the actual prop shape;
 * callers retain their host's event/ref types and leave key/ref in their original JSX positions.
 */
export function anatomyProps<Tag extends keyof JSX.IntrinsicElements, Props extends AnatomyClassProps>(
  _tag: Tag,
  props: Props & NoInfer<JSX.IntrinsicElements[Tag]>,
): Omit<Props, "className"> & { className: string };
export function anatomyProps(
  _tag: string,
  props: AnatomyClassProps,
): AnatomyClassProps & { className: string } {
  const final = { ...props };
  return {
    ...final,
    className: anatomyClass(final["data-scope"], final["data-part"], final.className),
  };
}

/** Refresh after imperative assignments, cloning or a class overwrite; attributes stay unchanged. */
export function syncAnatomy(element: Element): void {
  const next = anatomyClass(
    element.getAttribute("data-scope"),
    element.getAttribute("data-part"),
    element.getAttribute("class"),
  );
  if (next) element.setAttribute("class", next);
  else element.removeAttribute("class");
}

/** Sets the two behavior attributes explicitly, then updates their class hooks. */
export function setAnatomy(element: Element, scope: AnatomyValue, part: AnatomyValue): void {
  for (const [key, value] of [["data-scope", scope], ["data-part", part]] as const) {
    if (value === null || value === undefined) element.removeAttribute(key);
    else element.setAttribute(key, String(value));
  }
  syncAnatomy(element);
}
