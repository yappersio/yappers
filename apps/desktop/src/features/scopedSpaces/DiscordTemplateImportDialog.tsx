import { Eye, Hash, Lock, MessagesSquare, Volume2 } from "lucide-react";
import { useEffect, useReducer, useRef, type RefObject } from "react";
import { useNavigate } from "react-router";

import { uiSound } from "../../app/sounds/uiSounds";
import { buildSpaceRoute, productLocationState } from "../../app/router/routeDescriptors";
import { useSpaceTravel } from "../../app/shell/spaceTravel";
import { commandErrorCode } from "../../bridge/commandErrors";
import {
  discordTemplateCreate,
  discordTemplatePreview,
  type DiscordTemplateChannel,
  type DiscordTemplateRole,
  type DiscordTemplatePreview,
  type DiscordTemplateMissing,
} from "../../bridge/discordTemplateBridge";
import { commandErrorMessage } from "../../i18n/commandErrors";
import { useI18n } from "../../i18n/I18nProvider";
import { isImeKey } from "../../shared/ui/composite/sendMorphModel";
import { HubDialog } from "../../shared/ui/overlay/HubDialog";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubField } from "../../shared/ui/primitive/HubField";
import { HubLoading } from "../../shared/ui/primitive/HubLoading";
import { HubTextField } from "../../shared/ui/primitive/HubTextField";

import {
  DISCORD_IMPORT_START,
  DISCORD_PRIVACY_REQUIRED,
  discordImportReducer,
  type DiscordImportState,
} from "./discordTemplateImportFlow";
import { SPACE_NAME_MAX_BYTES, spaceNameError } from "./scopedCreateSpaceFlow";
import { fetchScopedSpaceList } from "./scopedSpaceQueries";
import { SCOPED_SPACE_LIST_KEY } from "./scopedSpaceQueryRuntime";
import { scopedSpaceQueryStore } from "./scopedSpaceQueryStore";
import { useRoleColor } from "./useRoleColor";

/**
 * Import from a Discord template (`docs/design/discord-template-import.md`):
 * its own dialog, opened from Create Space. Paste a link and Preview; the
 * host reads the link, asks first in Private mode (discord.com sees the IP
 * address), fetches the template and answers the Space it makes. The preview
 * shows an editable name, the channel tree, the roles with their colours and
 * what won't come over with why; Create builds it in one go. A Space that
 * lacks some parts ends on a list of them; one that lacks none opens at once.
 */
export function DiscordTemplateImportDialog({
  accountId,
  open,
  onClose,
}: {
  accountId: string;
  open: boolean;
  onClose(): void;
}) {
  const { locale, messages } = useI18n();
  const navigate = useNavigate();
  const travel = useSpaceTravel();
  const [state, dispatch] = useReducer(discordImportReducer, DISCORD_IMPORT_START);
  const linkRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    if (open) dispatch({ kind: "open" });
  }, [open]);

  function openSpace(spaceId: string) {
    onClose();
    const list = scopedSpaceQueryStore.getState().entries[SCOPED_SPACE_LIST_KEY];
    if (list?.kind === "spaceList" && list.spaces.some((space) => space.spaceId === spaceId)) {
      travel({ spaceId, keyboard: true });
    } else {
      void navigate(buildSpaceRoute(spaceId), { state: productLocationState(accountId) });
    }
  }

  async function fetchPreview(acknowledgeIp: boolean) {
    if (state.step !== "link") return;
    dispatch({ kind: "fetchStart" });
    try {
      dispatch({ kind: "fetched", preview: await discordTemplatePreview(state.link, acknowledgeIp) });
    } catch (failure) {
      const code = commandErrorCode(failure);
      if (code === DISCORD_PRIVACY_REQUIRED) dispatch({ kind: "askPrivacy" });
      else dispatch({ kind: "fetchFailed", message: commandErrorMessage(locale, code) });
    }
  }

  async function create() {
    if (state.step !== "preview") return;
    const nameError = spaceNameError(state.name, messages);
    if (nameError !== null) {
      dispatch({ kind: "nameError", message: nameError });
      return;
    }
    dispatch({ kind: "createStart" });
    try {
      const created = await discordTemplateCreate(state.preview.code, state.name.trim());
      await fetchScopedSpaceList(scopedSpaceQueryStore);
      uiSound("created");
      if (created.missing.length === 0) openSpace(created.spaceId);
      else dispatch({ kind: "created", spaceId: created.spaceId, missing: created.missing });
    } catch (failure) {
      dispatch({ kind: "createFailed", message: commandErrorMessage(locale, commandErrorCode(failure)) });
    }
  }

  return (
    <DiscordTemplateImportView
      open={open}
      state={state}
      linkRef={linkRef}
      onLinkChange={(value) => dispatch({ kind: "link", value })}
      onNameChange={(value) => dispatch({ kind: "name", value })}
      onPreview={() => void fetchPreview(false)}
      onPrivacyContinue={() => void fetchPreview(true)}
      onPrivacyCancel={() => dispatch({ kind: "privacyCancel" })}
      onBack={() => dispatch({ kind: "back" })}
      onCreate={() => void create()}
      onOpenSpace={(spaceId) => openSpace(spaceId)}
      onClose={() => (state.step === "done" ? openSpace(state.spaceId) : onClose())}
    />
  );
}

/** The dialog as `state` shows it, presentational. */
export function DiscordTemplateImportView({
  open,
  state,
  linkRef,
  onLinkChange,
  onNameChange,
  onPreview,
  onPrivacyContinue,
  onPrivacyCancel,
  onBack,
  onCreate,
  onOpenSpace,
  onClose,
  portal,
}: {
  open: boolean;
  state: DiscordImportState;
  linkRef?: RefObject<HTMLInputElement | null>;
  onLinkChange(value: string): void;
  onNameChange(value: string): void;
  onPreview(): void;
  onPrivacyContinue(): void;
  onPrivacyCancel(): void;
  onBack(): void;
  onCreate(): void;
  onOpenSpace(spaceId: string): void;
  onClose(): void;
  /** `false`: a static specimen (markup tests), rendered in place, not modal. */
  portal?: boolean;
}) {
  const { messages } = useI18n();
  const text = messages.createForms.discordImport;
  const busy = state.step !== "done" && state.busy;
  const footer = (() => {
    switch (state.step) {
      case "link":
        return (
          <HubButton
            type="button"
            variant="primary"
            state={state.busy ? "busy" : "idle"}
            disabled={state.link.trim().length === 0}
            onClick={onPreview}
          >
            {text.preview}
          </HubButton>
        );
      case "preview":
        return (
          <>
            <HubButton type="button" variant="secondary" disabled={state.busy} onClick={onBack}>
              {text.back}
            </HubButton>
            <HubButton
              type="button"
              variant="primary"
              state={state.busy ? "busy" : "idle"}
              onClick={onCreate}
            >
              {text.create}
            </HubButton>
          </>
        );
      case "done":
        return (
          <HubButton type="button" variant="primary" onClick={() => onOpenSpace(state.spaceId)}>
            {text.openSpace}
          </HubButton>
        );
    }
  })();
  const error = state.step === "done" ? null : state.error;
  return (
    <>
      <HubDialog
        open={open}
        onClose={onClose}
        title={state.step === "done" ? text.doneTitle : text.title}
        closeLabel={messages.common.close}
        size="md"
        initialFocus={state.step === "link" ? linkRef : undefined}
        dismissLocked={busy}
        busy={busy}
        feedback={error === null ? null : <span role="alert">{error}</span>}
        footer={footer}
        portal={portal}
      >
        <div data-scope="discord-import" data-part="body"
          className="hub-has-scope hub-scope-discord-import hub-has-part hub-part-body"
        >
          {state.step === "link" && (
            <>
              <HubField label={text.linkLabel} description={text.linkHint} messageLines={2} required>
                <HubTextField
                  ref={linkRef}
                  value={state.link}
                  inputMode="url"
                  autoComplete="off"
                  spellCheck={false}
                  disabled={state.busy}
                  onChange={(event) => onLinkChange(event.target.value)}
                  onKeyDown={(event) => {
                    if (event.key !== "Enter" || isImeKey(event.nativeEvent)) return;
                    if (state.link.trim().length > 0 && !state.busy) onPreview();
                  }}
                />
              </HubField>
              {state.busy && <HubLoading size="inline" label={text.fetching} step={text.fetching} />}
            </>
          )}
          {state.step === "preview" && (
            <PreviewBody
              preview={state.preview}
              name={state.name}
              nameError={state.nameError}
              busy={state.busy}
              onNameChange={onNameChange}
            />
          )}
          {state.step === "done" && <DoneBody missing={state.missing} />}
        </div>
      </HubDialog>
      <HubDialog
        open={open && state.step === "link" && state.askPrivacy}
        onClose={onPrivacyCancel}
        title={text.privacyTitle}
        description={text.privacyBody}
        closeLabel={messages.common.close}
        size="sm"
        titleWrap
        portal={portal}
        footer={
          <>
            <HubButton type="button" variant="secondary" onClick={onPrivacyCancel}>
              {text.privacyCancel}
            </HubButton>
            <HubButton type="button" variant="primary" onClick={onPrivacyContinue}>
              {text.privacyContinue}
            </HubButton>
          </>
        }
      />
    </>
  );
}

function PreviewBody({
  preview,
  name,
  nameError,
  busy,
  onNameChange,
}: {
  preview: DiscordTemplatePreview;
  name: string;
  nameError: string | null;
  busy: boolean;
  onNameChange(value: string): void;
}) {
  const { messages } = useI18n();
  const text = messages.createForms.discordImport;
  return (
    <>
      <HubField label={text.nameLabel} error={nameError} messageLines={1} required>
        <HubTextField
          value={name}
          maxLength={SPACE_NAME_MAX_BYTES}
          disabled={busy}
          onChange={(event) => onNameChange(event.target.value)}
        />
      </HubField>
      {busy && <HubLoading size="inline" label={text.building} step={text.building} />}
      <section data-scope="discord-import" data-part="section"
        className="hub-has-scope hub-scope-discord-import hub-has-part hub-part-section"
      >
        <h3 data-type="row-title">{text.channelsHeading}</h3>
        <ul data-scope="discord-import" data-part="tree"
          className="hub-has-scope hub-scope-discord-import hub-has-part hub-part-tree"
        >
          {preview.uncategorized.map((channel, index) => (
            <ChannelRow key={`u${index}`} channel={channel} />
          ))}
          {preview.categories.map((category, categoryIndex) => (
            <li key={`c${categoryIndex}`}>
              <span data-type="meta" data-scope="discord-import" data-part="category"
                className="hub-has-scope hub-scope-discord-import hub-has-part hub-part-category"
              >
                {category.name}
              </span>
              <ul data-scope="discord-import" data-part="tree"
                className="hub-has-scope hub-scope-discord-import hub-has-part hub-part-tree"
              >
                {category.channels.map((channel, index) => (
                  <ChannelRow key={index} channel={channel} />
                ))}
              </ul>
            </li>
          ))}
        </ul>
      </section>
      <section data-scope="discord-import" data-part="section"
        className="hub-has-scope hub-scope-discord-import hub-has-part hub-part-section"
      >
        <h3 data-type="row-title">{text.rolesHeading}</h3>
        {preview.roles.length === 0 ? (
          <p data-type="caption">{text.noRoles}</p>
        ) : (
          <ul data-scope="discord-import" data-part="roles"
            className="hub-has-scope hub-scope-discord-import hub-has-part hub-part-roles"
          >
            {preview.roles.map((role, index) => (
              <li key={index}>
                <RoleChip role={role} />
              </li>
            ))}
          </ul>
        )}
      </section>
      {preview.skipped.length > 0 && (
        <section data-scope="discord-import" data-part="section"
          className="hub-has-scope hub-scope-discord-import hub-has-part hub-part-section"
        >
          <h3 data-type="row-title">{text.skippedHeading}</h3>
          <ul data-scope="discord-import" data-part="skipped"
            className="hub-has-scope hub-scope-discord-import hub-has-part hub-part-skipped"
          >
            {preview.skipped.map((skip, index) => (
              <li key={index} data-type="caption">
                {skip.subject !== null && <strong>{skip.subject}: </strong>}
                {text.skipReason(skip.kind)}
                {skip.details.length > 0 && skip.kind !== "member_overwrites" && (
                  <span data-scope="discord-import" data-part="details"
                    className="hub-has-scope hub-scope-discord-import hub-has-part hub-part-details"
                  >
                    {` (${skip.details.join(", ")})`}
                  </span>
                )}
              </li>
            ))}
          </ul>
        </section>
      )}
    </>
  );
}

/** A role as the member list draws it: the shared role chip, in the role's colour made readable on the look. */
function RoleChip({ role }: { role: DiscordTemplateRole }) {
  const color = useRoleColor(role.color);
  return (
    <span data-scope="space-members" data-part="role-chip" data-role="role" data-user-text=""
      className="hub-has-scope hub-scope-space-members hub-has-part hub-part-role-chip"
      style={color === undefined ? undefined : { color }}
    >
      {role.name}
    </span>
  );
}

function ChannelRow({ channel }: { channel: DiscordTemplateChannel }) {
  const { messages } = useI18n();
  const text = messages.createForms.discordImport;
  const Icon = channel.kind === "voice" ? Volume2 : channel.kind === "forum" ? MessagesSquare : Hash;
  return (
    <li data-type="caption" data-scope="discord-import" data-part="channel"
      className="hub-has-scope hub-scope-discord-import hub-has-part hub-part-channel"
    >
      <Icon aria-hidden="true" size={16} />
      <span data-scope="discord-import" data-part="channel-name"
        className="hub-has-scope hub-scope-discord-import hub-has-part hub-part-channel-name"
      >
        {channel.name}
      </span>
      {channel.access === "private" && (
        <span data-scope="discord-import" data-part="tag"
          className="hub-has-scope hub-scope-discord-import hub-has-part hub-part-tag"
        >
          <Lock aria-hidden="true" size={14} />
          {text.private}
        </span>
      )}
      {channel.access === "read_only" && (
        <span data-scope="discord-import" data-part="tag"
          className="hub-has-scope hub-scope-discord-import hub-has-part hub-part-tag"
        >
          <Eye aria-hidden="true" size={14} />
          {text.readOnly}
        </span>
      )}
    </li>
  );
}

function DoneBody({ missing }: { missing: DiscordTemplateMissing[] }) {
  const { locale, messages } = useI18n();
  const text = messages.createForms.discordImport;
  return (
    <>
      <p data-type="caption">{text.doneMissing}</p>
      <ul data-scope="discord-import" data-part="skipped"
        className="hub-has-scope hub-scope-discord-import hub-has-part hub-part-skipped"
      >
        {missing.map((part, index) => (
          <li key={index} data-type="caption">
            <strong>
              {text.missingPart(part.part)}
              {part.name === null ? "" : ` ${part.name}`}
            </strong>
            {`: ${commandErrorMessage(locale, part.code)}`}
          </li>
        ))}
      </ul>
    </>
  );
}
