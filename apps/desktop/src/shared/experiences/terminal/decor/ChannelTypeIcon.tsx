import { Blocks, Lock, Megaphone, MessageSquareText, Volume2 } from "lucide-react";
import type { DecorSlotProps } from "../../../theme/decorSlots";

const CHANNEL_ICONS = {
  text: MessageSquareText, voice: Volume2, announcement: Megaphone, private: Lock, app: Blocks,
};

export function ChannelTypeIcon({ kind, children }: DecorSlotProps["ChannelTypeIcon"]) {
  const Icon = CHANNEL_ICONS[kind];
  return <Icon {...children.props} aria-hidden="true" />;
}

export function ChannelStart() {
  return <span data-scope="channel-start" data-part="root" aria-hidden="true"
    className="hub-scope-channel-start hub-part-root">
    <span data-scope="channel-start" data-part="mark"
      className="hub-scope-channel-start hub-part-mark">
      <MessageSquareText aria-hidden="true" />
    </span>
  </span>;
}
