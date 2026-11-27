// Import from a Discord template (`docs/design/discord-template-import.md`),
// the dialog's steps, pure: paste a link, see the preview (an editable name,
// the channel tree, the roles and what won't come over), then Create. A
// Private-mode refusal before the fetch asks first; Create that leaves parts
// out ends on a list of them, with the Space already usable.

import type {
  DiscordTemplateMissing,
  DiscordTemplatePreview,
} from "../../bridge/discordTemplateBridge";

/** The host's refusal while Private mode waits for the IP notice. */
export const DISCORD_PRIVACY_REQUIRED = "discord_template_privacy_required";

/** The first step: the pasted link. */
export interface DiscordLinkStep {
  step: "link";
  link: string;
  error: string | null;
  busy: boolean;
  /** The IP notice is open over the dialog. */
  askPrivacy: boolean;
}

export type DiscordImportState =
  | DiscordLinkStep
  | {
      step: "preview";
      link: string;
      preview: DiscordTemplatePreview;
      name: string;
      nameError: string | null;
      error: string | null;
      busy: boolean;
    }
  | { step: "done"; spaceId: string; missing: DiscordTemplateMissing[] };

export const DISCORD_IMPORT_START: DiscordLinkStep = {
  step: "link",
  link: "",
  error: null,
  busy: false,
  askPrivacy: false,
};

export type DiscordImportAction =
  | { kind: "open" }
  | { kind: "link"; value: string }
  | { kind: "fetchStart" }
  | { kind: "askPrivacy" }
  | { kind: "privacyCancel" }
  | { kind: "fetchFailed"; message: string }
  | { kind: "fetched"; preview: DiscordTemplatePreview }
  | { kind: "name"; value: string }
  | { kind: "nameError"; message: string }
  | { kind: "createStart" }
  | { kind: "createFailed"; message: string }
  | { kind: "created"; spaceId: string; missing: DiscordTemplateMissing[] }
  | { kind: "back" };

export function discordImportReducer(
  state: DiscordImportState,
  action: DiscordImportAction,
): DiscordImportState {
  switch (action.kind) {
    case "open":
      return DISCORD_IMPORT_START;
    case "link":
      return state.step === "link" && !state.busy
        ? { ...state, link: action.value, error: null }
        : state;
    case "fetchStart":
      return state.step === "link" ? { ...state, busy: true, error: null, askPrivacy: false } : state;
    case "askPrivacy":
      return state.step === "link" ? { ...state, busy: false, askPrivacy: true } : state;
    case "privacyCancel":
      return state.step === "link" ? { ...state, askPrivacy: false } : state;
    case "fetchFailed":
      return state.step === "link" ? { ...state, busy: false, error: action.message } : state;
    case "fetched":
      return state.step === "link"
        ? {
            step: "preview",
            link: state.link,
            preview: action.preview,
            name: action.preview.name,
            nameError: null,
            error: null,
            busy: false,
          }
        : state;
    case "name":
      return state.step === "preview" && !state.busy
        ? { ...state, name: action.value, nameError: null }
        : state;
    case "nameError":
      return state.step === "preview" ? { ...state, nameError: action.message } : state;
    case "createStart":
      return state.step === "preview" ? { ...state, busy: true, error: null } : state;
    case "createFailed":
      return state.step === "preview" ? { ...state, busy: false, error: action.message } : state;
    case "created":
      return state.step === "preview"
        ? { step: "done", spaceId: action.spaceId, missing: action.missing }
        : state;
    case "back":
      return state.step === "preview" && !state.busy
        ? { ...DISCORD_IMPORT_START, link: state.link }
        : state;
  }
}
