// The template language picker's rules (decision 2026-11-29): the chosen
// language loads that locale's template file, and its suggested name replaces
// the field only while the person has not edited the name themselves. The
// interface language never changes here.

import type { Locale } from "../../../i18n/locale";
import { builtinSpaceTemplate } from "../../spaceTemplates/builtinSpaceTemplates";
import type { SpaceTemplatePlan } from "../../spaceTemplates/format";

import type { FirstSpaceTemplateId } from "./firstRunModel";

export interface FirstSpaceTemplateDraft {
  plan: SpaceTemplatePlan;
  /** The suggested Space name, or the person's own once they edited it. */
  name: string;
}

/** The draft a template choice starts with, in `locale`'s file. */
export function templateDraftForLanguage(
  locale: Locale,
  id: FirstSpaceTemplateId,
): FirstSpaceTemplateDraft {
  const plan = builtinSpaceTemplate(locale, id);
  return { plan, name: plan.name };
}

/** The draft after the template language changes; an edited name is kept. */
export function withTemplateLanguage(
  draft: FirstSpaceTemplateDraft,
  locale: Locale,
  id: FirstSpaceTemplateId,
  nameEdited: boolean,
): FirstSpaceTemplateDraft {
  const plan = builtinSpaceTemplate(locale, id);
  return { plan, name: nameEdited ? draft.name : plan.name };
}
