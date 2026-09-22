import { useNavigate } from "react-router";

import {
  buildScopedSpaceChannelRoute,
  productLocationState,
} from "../../app/router/routeDescriptors";
import { useI18n } from "../../i18n/I18nProvider";

import { ScopedNameDialog } from "./ScopedNameDialog";
import { createScopedChannelAction } from "./scopedSpaceActions";
import { scopedSpaceQueryStore } from "./scopedSpaceQueryStore";

export function ScopedCreateChannelDialog({
  accountId,
  spaceId,
  open,
  onClose,
}: {
  accountId: string;
  spaceId: string;
  open: boolean;
  onClose(): void;
}) {
  const { messages } = useI18n();
  const navigate = useNavigate();

  return (
    <ScopedNameDialog
      open={open}
      onClose={onClose}
      titleText={messages.scopedSpaces.createChannelDialogTitle}
      fieldLabel={messages.scopedSpaces.channelNameLabel}
      requiredMessage={messages.scopedSpaces.channelNameRequired}
      submitLabel={messages.scopedSpaces.create}
      busyLabel={messages.scopedSpaces.creating}
      onSubmit={async (name) => {
        const result = await createScopedChannelAction(
          scopedSpaceQueryStore,
          spaceId,
          name,
        );
        if (result.ok) {
          void navigate(buildScopedSpaceChannelRoute(spaceId, result.channelId), {
            state: productLocationState(accountId),
          });
        }
        return result;
      }}
    />
  );
}
