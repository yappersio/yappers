import { useState } from "react";

import type { McpGrantKey, McpScope } from "../../bridge/localBotMcpBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { HubDialog } from "../../shared/ui/overlay/HubDialog";
import { HubBadge } from "../../shared/ui/primitive/HubBadge";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { ScopeAdder } from "./ScopeAdder";
import {
  addTargets, kindsFor, removeTarget, targetKey, type ScopeDirectory, type ScopeSide,
} from "./scopeModel";
import { useChipLabel } from "./useChipLabel";

/** Edits one permission's scope: what is allowed and what is left out. Save sends it whole. */
export function ScopeEditor({ grant, title, scope, directory, busy, onSave, onClose }: {
  grant: McpGrantKey;
  title: string;
  scope: McpScope;
  directory: ScopeDirectory;
  busy: boolean;
  onSave(scope: McpScope): void;
  onClose(): void;
}) {
  const { messages } = useI18n();
  const text = messages.bots.ai;
  const label = useChipLabel(directory);
  const [draft, setDraft] = useState(scope);
  const sides: [ScopeSide, string][] = [["include", text.allowed], ["exclude", text.except]];

  return (
    <HubDialog open onClose={onClose} title={title} size="md" closeLabel={messages.common.close}
      footer={(
        <>
          <HubButton type="button" variant="ghost" onClick={onClose}>
            {messages.common.cancel}</HubButton>
          <HubButton type="button" variant="primary" disabled={busy} onClick={() => onSave(draft)}>
            {messages.common.save}</HubButton>
        </>
      )}>
      <div className="my-bots-room">
        {sides.map(([side, heading]) => (
          <div key={side} className="my-bots-room">
            <strong data-type="row-title">{heading}</strong>
            {draft[side].length === 0 && <p data-type="caption">{text.scopeEmpty}</p>}
            <ul className="my-bots-chips">
              {draft[side].map((target) => (
                <li key={targetKey(target)}>
                  <HubBadge kind="label" value={label(target)} />
                  <HubButton type="button" variant="ghost" size="sm"
                    aria-label={text.removeChip(label(target))}
                    onClick={() => setDraft({ ...draft, [side]: removeTarget(draft[side], target) })}>
                    {text.removeFolder}</HubButton>
                </li>
              ))}
            </ul>
            <ScopeAdder kinds={kindsFor(grant)} directory={directory}
              onAdd={(added) => setDraft({ ...draft, [side]: addTargets(draft[side], added) })} />
          </div>
        ))}
      </div>
    </HubDialog>
  );
}
