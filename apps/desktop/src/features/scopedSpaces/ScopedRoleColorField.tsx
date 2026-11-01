import { useI18n } from "../../i18n/I18nProvider";
import { HubColorPicker } from "../../shared/ui/primitive/HubColorPicker";
import type { HubFieldControlProps } from "../../shared/ui/primitive/HubField";
import { ROLE_COLOR_PALETTE, roleColorText } from "./roleColor";

export function ScopedRoleColorField(props: HubFieldControlProps & {
  text: string; onTextChange(text: string): void; onBlur?(): void; disabled?: boolean;
}) {
  const { messages } = useI18n();
  const words = messages.roleLooks;
  return <HubColorPicker {...props} label={words.colorLabel} noneLabel={words.colorNone}
    customLabel={words.colorCustomLabel} placeholder={words.colorCustomPlaceholder}
    swatches={ROLE_COLOR_PALETTE.map(s => ({
      value: roleColorText(s.color), label: words.colorName(s.id) }))} />;
}
