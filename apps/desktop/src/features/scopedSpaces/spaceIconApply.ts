// Applying a prepared Space icon when the Space's icon may have changed under the reader (test
// round 1, T9). The crop dialog opens over the icon the Space had (`openedOver`); another member
// with `manage_space` can set a new one meanwhile, and applying would silently replace theirs. So
// when the icon is not the one the dialog opened over, the reader is asked first, and the state is
// read again when the question is accepted: an icon that changed once more meanwhile refuses with
// a line, and the reader decides again. Pure of React and of the confirm service, so the rules are
// tested without either.

import type { PhotoApplyResult } from "../../shared/ui/photo/PhotoCropDialog";
import type { EncodedPhoto } from "../../shared/ui/photo/photoEncoding";

/** The lines a refused icon change says for the two ways the reader's standing can change under them. */
export interface SpaceIconRefusals {
  /** The permission is gone (`manage_space` was taken away, or the Space rejected the change). */
  notAllowed: string;
  /** The Space is gone: deleted, or this account left or was removed. */
  gone: string;
  /** Any other code. */
  other(code: string): string;
}

/** What to tell the reader when the backend refused the icon change with `code`. */
export function spaceIconRefusal(code: string, lines: SpaceIconRefusals): string {
  switch (code) {
    case "scoped_rejected":
      return lines.notAllowed;
    case "scoped_not_found":
    case "scoped_not_member":
      return lines.gone;
    default:
      return lines.other(code);
  }
}

export interface SpaceIconApplyDeps {
  /** The icon the dialog opened over: an operation id, or null for none. */
  openedOver: string | null;
  /** The operation id of the Space's icon as the Space list holds it now. */
  current(): string | null;
  /** Writes the photo as the Space's icon. */
  save(photo: EncodedPhoto): Promise<PhotoApplyResult>;
  /**
   * Asks whether to replace the icon set meanwhile; `action` runs when the reader accepts, while
   * the question stays open, and a failure it returns shows in the question. Resolves whether the
   * reader went through with it.
   */
  askReplace(action: () => Promise<{ ok: true } | { ok: false; message: string }>): Promise<boolean>;
  /** What to say when the icon changed again while the question was open. */
  changedAgain: string;
}

export async function applySpaceIcon(deps: SpaceIconApplyDeps, photo: EncodedPhoto): Promise<PhotoApplyResult> {
  const seen = deps.current();
  if (seen === deps.openedOver) return deps.save(photo);
  const replaced = await deps.askReplace(async () => {
    if (deps.current() !== seen) return { ok: false, message: deps.changedAgain };
    const outcome = await deps.save(photo);
    return outcome.ok ? { ok: true } : { ok: false, message: outcome.message ?? deps.changedAgain };
  });
  // Declined: the dialog stays open, and its notice already says why the question was asked.
  return replaced ? { ok: true } : { ok: false, message: null };
}
