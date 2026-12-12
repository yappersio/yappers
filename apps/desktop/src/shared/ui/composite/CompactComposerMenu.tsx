import { Camera, Files, Images, ListChecks, Plus } from "lucide-react";
import { useRef, type ChangeEvent } from "react";
import { useMobileCopy } from "../../../mobile/mobileCopy";
import { HubIconButton } from "../primitive/HubButton";
import { HubMenu, type HubMenuItem } from "../primitive/HubMenu";

/** Phone file inputs stage through onFiles. Narrow desktop windows keep the native picker. */
export function CompactComposerMenu({
  onAttach, onFiles, onCreatePoll, createPollLabel, disabled, busy, fileLabel, items = [],
}: {
  onAttach(): void;
  onFiles?(files: File[]): Promise<void>;
  onCreatePoll?(): void;
  createPollLabel?: string;
  disabled: boolean;
  busy: boolean;
  fileLabel: string;
  items?: readonly HubMenuItem[];
}) {
  const copy = useMobileCopy();
  const photos = useRef<HTMLInputElement>(null);
  const files = useRef<HTMLInputElement>(null);
  const camera = useRef<HTMLInputElement>(null);
  async function selected(event: ChangeEvent<HTMLInputElement>) {
    const source = event.currentTarget;
    const selectedFiles = Array.from(source.files ?? []);
    try {
      if (!disabled && selectedFiles.length > 0) await onFiles?.(selectedFiles);
    } finally {
      source.value = "";
    }
  }
  const icon = <Plus aria-hidden="true" focusable={false} />;
  if (disabled) return <HubIconButton label={fileLabel} icon={icon} disabled aria-busy={busy || undefined} />;
  const actions: HubMenuItem[] = onFiles ? [
    { id: "attach-photos", label: copy.photos, icon: <Images size={22} />, onSelect: () => photos.current?.click() },
    { id: "attach-files", label: copy.files, icon: <Files size={22} />, onSelect: () => files.current?.click() },
    { id: "attach-camera", label: copy.camera, icon: <Camera size={22} />, onSelect: () => camera.current?.click() },
  ] : [{ id: "attach-files", label: fileLabel, icon: <Files size={20} />, onSelect: onAttach }];
  if (onCreatePoll) {
    actions.push({ id: "create-poll", label: createPollLabel ?? "", icon: <ListChecks size={22} />, onSelect: onCreatePoll });
  }
  return (
    <>
      <HubMenu label={copy.attachments} items={[...actions, ...items]} trigger={{ kind: "icon", icon }} />
      {onFiles && <>
        <input ref={photos} type="file" accept="image/*" multiple hidden tabIndex={-1} onChange={selected} />
        <input ref={files} type="file" multiple hidden tabIndex={-1} onChange={selected} />
        <input ref={camera} type="file" accept="image/*" capture="environment" hidden tabIndex={-1} onChange={selected} />
      </>}
    </>
  );
}
