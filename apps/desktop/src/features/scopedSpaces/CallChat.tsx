import { Hash } from "lucide-react";
import { useRef } from "react";
import type { ScopedPermission } from "../../bridge/scopedChannelPermissionsBridge";
import { scopedChannelCapabilities } from "./scopedChannelPermissionsModel";
import { useScopedChannelPermissions } from "./useScopedChannelPermissions";
import { ScopedChannelView, type ScopedChannelViewProps } from "./ScopedChannelView";
import { scopedSpaceQueryStore, useScopedSpaceQuery } from "./scopedSpaceQueryStore";
import { scopedChannelMessagesKey } from "./scopedSpaceQueryRuntime";
import { useScopedRouteQuerySync } from "./scopedRouteQuerySync";

type Props = Omit<ScopedChannelViewProps, "entry" | "composerRef" | "highlightId"
  | "onHighlightEnd" | "canPin" | "canReact" | "canAttachFiles"> & {
  /** The reader's Space permissions, which the chat's own overrides adjust (7f). */
  spacePermissions: readonly ScopedPermission[];
};

/** A voice call's chat under the call: the channel's live view with its own permissions. */
export function CallChat({ spacePermissions, ...props }: Props) {
  const composer = useRef<HTMLTextAreaElement>(null);
  const can = scopedChannelCapabilities(spacePermissions, useScopedChannelPermissions(
    props.accountId, props.spaceId, props.channel.channelId));
  const entry = useScopedSpaceQuery(props.accountId,
    scopedChannelMessagesKey(props.spaceId, props.channel.channelId));
  useScopedRouteQuerySync(scopedSpaceQueryStore, { kind: "channel", spaceId: props.spaceId,
    channelId: props.channel.channelId });
  return <div className="call-chat" data-scope="call-chat" data-part="root">
    <h2 className="call-chat-heading" data-user-text="" dir="auto">
      <Hash aria-hidden="true" size={16} />
      <span>{props.channel.name}</span>
    </h2>
    <ScopedChannelView {...props} entry={entry} composerRef={composer}
      canPin={can.pin} canReact={can.react} canAttachFiles={can.attachFiles}
      highlightId={null} onHighlightEnd={() => {}} />
  </div>;
}
