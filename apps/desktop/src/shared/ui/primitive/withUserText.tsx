import type { ReactNode } from "react";

/**
 * `text`, our own copy around a user-written `name` ("Pinned in #general"), with that name marked
 * as user text: a look that sets its titles in capitals keeps the copy's casing and draws the name
 * exactly as typed (styles/base/user-text.css). Without the name in it, `text` as it is.
 */
export function withUserText(text: string, name: string | null | undefined): ReactNode {
  const at = name === null || name === undefined || name === "" ? -1 : text.indexOf(name);
  if (at < 0 || name === null || name === undefined) return text;
  return (
    <>
      {text.slice(0, at)}
      <span data-user-text="">{name}</span>
      {text.slice(at + name.length)}
    </>
  );
}
