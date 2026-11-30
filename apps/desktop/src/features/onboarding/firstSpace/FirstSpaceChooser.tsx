// The first-Space window's first step: Make my own, the eight starter
// templates, and the existing Discord import as one more row.

import {
  ChevronRight,
  FileInput,
  Gamepad2,
  Globe2,
  GraduationCap,
  Import,
  MapPin,
  PenLine,
  School,
  Sparkles,
  Swords,
  UsersRound,
} from "lucide-react";
import type { RefObject } from "react";

import { useI18n } from "../../../i18n/I18nProvider";

import { FIRST_SPACE_TEMPLATE_IDS, type FirstSpaceTemplateId } from "./firstRunModel";

const TEMPLATE_ICON = {
  gaming: Gamepad2,
  friends: UsersRound,
  study: GraduationCap,
  community: Globe2,
  creators: Sparkles,
  school: School,
  local: MapPin,
  "fantasy-rpg": Swords,
} as const;

export function FirstSpaceChooser({
  firstRowRef,
  onChooseOwn,
  onChooseTemplate,
  onImportTemplate,
  onImportDiscord,
}: {
  firstRowRef: RefObject<HTMLButtonElement | null>;
  onChooseOwn(): void;
  onChooseTemplate(id: FirstSpaceTemplateId): void;
  onImportTemplate?(): void;
  onImportDiscord?(): void;
}) {
  const { messages } = useI18n();
  const text = messages.firstSpace;
  return (
    <div data-scope="first-space" data-part="chooser" className="hub-has-scope hub-scope-first-space hub-has-part hub-part-chooser">
      <button
        ref={firstRowRef}
        type="button"
        data-scope="first-space"
        data-part="row"
        data-kind="own"
        data-autofocus=""
        aria-label={text.makeMyOwn}
        aria-describedby="first-space-own-note"
        className="hub-has-scope hub-scope-first-space hub-has-part hub-part-row"
        onClick={onChooseOwn}
      >
        <span data-scope="first-space" data-part="row-icon" aria-hidden="true"
          className="hub-has-scope hub-scope-first-space hub-has-part hub-part-row-icon"
        >
          <PenLine size={18} />
        </span>
        <span data-scope="first-space" data-part="row-text" className="hub-has-scope hub-scope-first-space hub-has-part hub-part-row-text">
          <span data-scope="first-space" data-part="row-title" data-type="row-title"
            className="hub-has-scope hub-scope-first-space hub-has-part hub-part-row-title"
          >
            {text.makeMyOwn}
          </span>
          <span id="first-space-own-note" data-scope="first-space" data-part="row-note" data-type="caption"
            className="hub-has-scope hub-scope-first-space hub-has-part hub-part-row-note"
          >
            {text.makeMyOwnDescription}
          </span>
        </span>
        <ChevronRight data-scope="first-space" data-part="row-chevron" aria-hidden="true" size={18}
          className="hub-has-scope hub-scope-first-space hub-has-part hub-part-row-chevron" />
      </button>
      <h3 data-scope="first-space" data-part="section" data-type="section-label"
        className="hub-has-scope hub-scope-first-space hub-has-part hub-part-section"
      >
        {text.templatesHeading}
      </h3>
      <ul data-scope="first-space" data-part="rows" className="hub-has-scope hub-scope-first-space hub-has-part hub-part-rows">
        {FIRST_SPACE_TEMPLATE_IDS.map((id) => {
          const Icon = TEMPLATE_ICON[id];
          return (
            <li key={id}>
              <button
                type="button"
                data-scope="first-space"
                data-part="row"
                data-kind="template"
                data-template={id}
                aria-label={text.templates[id]}
                aria-describedby={`first-space-${id}-note`}
                className="hub-has-scope hub-scope-first-space hub-has-part hub-part-row"
                onClick={() => onChooseTemplate(id)}
              >
                <span data-scope="first-space" data-part="row-icon" aria-hidden="true"
                  className="hub-has-scope hub-scope-first-space hub-has-part hub-part-row-icon"
                >
                  <Icon size={18} />
                </span>
                <span data-scope="first-space" data-part="row-text" className="hub-has-scope hub-scope-first-space hub-has-part hub-part-row-text">
                  <span data-scope="first-space" data-part="row-title" data-type="row-title"
                    className="hub-has-scope hub-scope-first-space hub-has-part hub-part-row-title"
                  >
                    {text.templates[id]}
                  </span>
                  <span id={`first-space-${id}-note`} data-scope="first-space" data-part="row-note" data-type="caption"
                    className="hub-has-scope hub-scope-first-space hub-has-part hub-part-row-note"
                  >
                    {text.templateDescriptions[id]}
                  </span>
                </span>
                <ChevronRight data-scope="first-space" data-part="row-chevron" aria-hidden="true" size={18}
                  className="hub-has-scope hub-scope-first-space hub-has-part hub-part-row-chevron" />
              </button>
            </li>
          );
        })}
      </ul>
      {onImportTemplate !== undefined && (
        <button
          type="button"
          data-scope="first-space"
          data-part="row"
          data-kind="import-template"
          aria-label={text.importTemplate}
          className="hub-has-scope hub-scope-first-space hub-has-part hub-part-row"
          onClick={onImportTemplate}
        >
          <span data-scope="first-space" data-part="row-icon" aria-hidden="true"
            className="hub-has-scope hub-scope-first-space hub-has-part hub-part-row-icon"
          >
            <FileInput size={18} />
          </span>
          <span data-scope="first-space" data-part="row-text" className="hub-has-scope hub-scope-first-space hub-has-part hub-part-row-text">
            <span data-scope="first-space" data-part="row-title" data-type="row-title"
              className="hub-has-scope hub-scope-first-space hub-has-part hub-part-row-title"
            >
              {text.importTemplate}
            </span>
          </span>
          <ChevronRight data-scope="first-space" data-part="row-chevron" aria-hidden="true" size={18}
            className="hub-has-scope hub-scope-first-space hub-has-part hub-part-row-chevron" />
        </button>
      )}
      {onImportDiscord !== undefined && (
        <button
          type="button"
          data-scope="first-space"
          data-part="row"
          data-kind="import"
          aria-label={text.discordImport}
          className="hub-has-scope hub-scope-first-space hub-has-part hub-part-row"
          onClick={onImportDiscord}
        >
          <span data-scope="first-space" data-part="row-icon" aria-hidden="true"
            className="hub-has-scope hub-scope-first-space hub-has-part hub-part-row-icon"
          >
            <Import size={18} />
          </span>
          <span data-scope="first-space" data-part="row-text" className="hub-has-scope hub-scope-first-space hub-has-part hub-part-row-text">
            <span data-scope="first-space" data-part="row-title" data-type="row-title"
              className="hub-has-scope hub-scope-first-space hub-has-part hub-part-row-title"
            >
              {text.discordImport}
            </span>
          </span>
          <ChevronRight data-scope="first-space" data-part="row-chevron" aria-hidden="true" size={18}
            className="hub-has-scope hub-scope-first-space hub-has-part hub-part-row-chevron" />
        </button>
      )}
    </div>
  );
}
