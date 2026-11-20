import { Blocks, Hash, Lock, Megaphone } from "lucide-react";
import { useState } from "react";
import type { ScopedChannelSummary } from "../bridge/scopedSpacesBridge";
import { useI18n } from "../i18n/I18nProvider";
import { useDecor } from "../shared/theme/decorSlots";
import { HubDialog } from "../shared/ui/overlay/HubDialog";
import { MobileHeaderPrimary } from "./MobileHeaderPrimary";
import "./MobileSpaceControls.css";

/** Access context stays visible; tap opens the full topic and channel details. */
export function MobileChannelIdentity({ channel }: { channel: ScopedChannelSummary }) {
  const { messages } = useI18n();
  const [open, setOpen] = useState(false);
  const text = messages.scopedSpaces;
  const TypeIcon = useDecor("ChannelTypeIcon");
  const readOnly = channel.mode === "read_only";
  const app = channel.channelType === "app";
  const Icon = app ? Blocks : channel.isPrivate ? Lock : readOnly ? Megaphone : Hash;
  const labels = [channel.isPrivate ? text.privateLabel : null, readOnly ? text.readOnlyLabel : null].filter(Boolean).join(" · ");
  const title = messages.spaceManage.channelTopicPanelTitle(channel.name);
  return <>
    <MobileHeaderPrimary><button type="button" className="mobile-channel-identity" aria-label={title} onClick={() => setOpen(true)}>
      <TypeIcon kind={app ? "app" : channel.isPrivate ? "private" : readOnly ? "announcement" : "text"}>
        <Icon size={20} aria-hidden="true" />
      </TypeIcon><span><strong data-user-text="" dir="auto">{channel.name}</strong>
        {(labels || channel.topic) && <small dir="auto" data-user-text={!labels ? "" : undefined}>{labels || channel.topic}</small>}</span>
    </button></MobileHeaderPrimary>
    <HubDialog open={open} onClose={() => setOpen(false)} title={title} closeLabel={text.close} size="sm">
      {labels && <p>{labels}</p>}
      {channel.topic && <p className="mobile-channel-topic" data-user-text="" dir="auto">{channel.topic}</p>}
    </HubDialog>
  </>;
}
