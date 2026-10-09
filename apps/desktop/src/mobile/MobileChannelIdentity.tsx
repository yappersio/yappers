import { Hash, Lock, Megaphone } from "lucide-react";
import { useState } from "react";
import type { ScopedChannelSummary } from "../bridge/scopedSpacesBridge";
import { useI18n } from "../i18n/I18nProvider";
import { userTextLang } from "../shared/theme/userTextLang";
import { HubDialog } from "../shared/ui/overlay/HubDialog";
import { MobileHeaderPrimary } from "./MobileHeaderPrimary";
import "./MobileSpaceControls.css";

/** Access context stays visible; tap opens the full topic and channel details. */
export function MobileChannelIdentity({ channel }: { channel: ScopedChannelSummary }) {
  const { messages } = useI18n();
  const [open, setOpen] = useState(false);
  const text = messages.scopedSpaces;
  const readOnly = channel.mode === "read_only";
  const Icon = channel.isPrivate ? Lock : readOnly ? Megaphone : Hash;
  const labels = [channel.isPrivate ? text.privateLabel : null, readOnly ? text.readOnlyLabel : null].filter(Boolean).join(" · ");
  const title = messages.spaceManage.channelTopicPanelTitle(channel.name);
  return <>
    <MobileHeaderPrimary><button type="button" className="mobile-channel-identity" aria-label={title} onClick={() => setOpen(true)}>
      <Icon size={20} aria-hidden="true" /><span><strong lang={userTextLang(channel.name)} dir="auto">{channel.name}</strong>
        <small dir="auto">{labels || channel.topic || text.e2eeShort}</small></span>
    </button></MobileHeaderPrimary>
    <HubDialog open={open} onClose={() => setOpen(false)} title={title} closeLabel={text.close} size="sm">
      {labels && <p>{labels}</p>}
      {channel.topic && <p className="mobile-channel-topic" lang={userTextLang(channel.topic)} dir="auto">{channel.topic}</p>}
      <p>{text.e2eeStatement}</p>
    </HubDialog>
  </>;
}
