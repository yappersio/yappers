import { useMemo, useState } from "react";

import type { McpTarget } from "../../bridge/localBotMcpBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { HubSelect } from "../../shared/ui/overlay/HubSelect";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubCheckbox, HubCheckboxGroup } from "../../shared/ui/primitive/HubCheckbox";
import {
  fixedTarget, needsPick, pickGroups, targetKey, type ScopeDirectory, type TargetKind,
} from "./scopeModel";

/** Chooses what to put in a scope: a kind, then (for most kinds) one or more things of it. */
export function ScopeAdder({ kinds, directory, onAdd }: {
  kinds: readonly TargetKind[];
  directory: ScopeDirectory;
  onAdd(targets: McpTarget[]): void;
}) {
  const text = useI18n().messages.bots.ai;
  const [kind, setKind] = useState<TargetKind | null>(null);
  const [picked, setPicked] = useState<McpTarget[]>([]);
  const selected = useMemo(() => new Set(picked.map(targetKey)), [picked]);
  const groups = useMemo(() => (kind ? pickGroups(kind, directory) : []), [kind, directory]);
  const empty = groups.every((group) => group.options.length === 0);
  const fixed = kind ? fixedTarget(kind) : null;

  function add(targets: McpTarget[]) {
    onAdd(targets);
    setKind(null);
    setPicked([]);
  }

  return (
    <div className="my-bots-room">
      <HubSelect label={text.kindLabel} value={kind} width="match" placeholder={text.kindLabel}
        options={kinds.map((item) => ({ value: item, label: text.kinds[item] }))}
        onValueChange={(value) => {
          setKind(value as TargetKind);
          setPicked([]);
        }} />
      {kind && needsPick(kind) && (empty
        ? <p data-type="caption">{text.nothingToPick}</p>
        : groups.map((group) => (
          <HubCheckboxGroup key={group.space ?? kind} legend={group.space ?? text.kinds[kind]}>
            {group.options.map(({ label, target }) => (
              <HubCheckbox key={targetKey(target)} label={label}
                checked={selected.has(targetKey(target))}
                onCheckedChange={(checked) => setPicked(checked
                  ? [...picked, target]
                  : picked.filter((item) => targetKey(item) !== targetKey(target)))} />
            ))}
          </HubCheckboxGroup>
        )))}
      {kind && (
        <div className="my-bots-actions">
          <HubButton type="button" variant="secondary" size="sm"
            disabled={fixed === null && picked.length === 0}
            onClick={() => add(fixed ? [fixed] : picked)}>{text.add}</HubButton>
        </div>
      )}
    </div>
  );
}
