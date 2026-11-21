import { useState } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import { HubAccordion, type HubAccordionItem } from "../../shared/ui/primitive/HubAccordion";
import { SettingsGroup, SettingsPage } from "./SettingsPage";
import { helpTopics } from "./helpTopics";

/**
 * Settings > Help: one group per topic, each a list of "if X happens" questions that open
 * to their short answer. Any number can be open at once; nothing is remembered.
 */
export function SettingsHelpSection() {
  const { messages } = useI18n();
  const text = messages.help;
  const [open, setOpen] = useState<readonly string[]>([]);

  return (
    <SettingsPage titleId="settings-help-title" title={text.title} description={text.description}>
      {helpTopics(text).map((topic) => {
        const items: HubAccordionItem[] = topic.entries.map((entry) => ({
          id: entry.id,
          trigger: entry.q,
          content: (
            <p data-scope="settings-page" data-part="help-answer" data-type="body"
              className="hub-has-scope hub-scope-settings-page hub-has-part hub-part-help-answer"
            >{entry.a}</p>
          ),
        }));
        return (
          <SettingsGroup key={topic.id} title={topic.title}>
            <HubAccordion mode="multiple" items={items} value={open} onValueChange={setOpen} />
          </SettingsGroup>
        );
      })}
    </SettingsPage>
  );
}
