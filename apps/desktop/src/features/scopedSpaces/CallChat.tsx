import { useScopedChannelPermissions } from "./useScopedChannelPermissions";
import { useRef } from "react";
import { ScopedChannelView, type ScopedChannelViewProps } from "./ScopedChannelView";
import { scopedSpaceQueryStore, useScopedSpaceQuery } from "./scopedSpaceQueryStore";
import { scopedChannelMessagesKey } from "./scopedSpaceQueryRuntime";
import { useScopedRouteQuerySync } from "./scopedRouteQuerySync";

type Props = Omit<ScopedChannelViewProps,
  "entry" | "composerRef" | "highlightId" | "onHighlightEnd">;
export function CallChat(props: Props) {
  const composer = useRef<HTMLTextAreaElement>(null);
  const permissions = useScopedChannelPermissions(props.accountId, props.spaceId,
    props.channel.channelId);
  const entry = useScopedSpaceQuery(props.accountId,
    scopedChannelMessagesKey(props.spaceId, props.channel.channelId));
  useScopedRouteQuerySync(scopedSpaceQueryStore, { kind: "channel", spaceId: props.spaceId,
    channelId: props.channel.channelId });
  return <ScopedChannelView {...props} entry={entry} composerRef={composer}
    canPin={permissions?.permissions.includes("pin_messages") ?? props.canPin}
    canReact={permissions?.permissions.includes("add_reactions") ?? props.canReact}
    canAttachFiles={permissions?.permissions.includes("attach_files") ?? props.canAttachFiles}
    highlightId={null} onHighlightEnd={() => {}} />;
}
