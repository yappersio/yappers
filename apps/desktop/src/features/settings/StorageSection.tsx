// Settings > Storage: one view of the local storage core. Usage by chat and
// kind, the downloaded files with select/delete/unshare, Yapp state, the
// automatic cache limit, and pruning by age or down to a size. The host
// enforces last-copy protection; this screen only asks for the one
// confirmation it needs.

import { useVirtualizer } from "@tanstack/react-virtual";
import { Save, ShieldCheck, Trash2, Undo2 } from "lucide-react";
import { useEffect, useMemo, useRef, useState } from "react";

import {
  commandErrorCode,
  getContentResourceSettings,
  updateContentResourceSettings,
  type ContentResourceSettings,
} from "../../bridge/backend";
import { previewContentResourceSettings } from "../../bridge/contentResourceBridge";
import {
  downloadBinding,
} from "../../bridge/downloadsBridge";
import {
  STORAGE_KINDS,
  storageDelete,
  storagePrune,
  storageSnapshot,
  storageUnshare,
  type StorageFile,
  type StorageKind,
  type StorageSnapshot,
} from "../../bridge/storageBridge";
import { formatBytes, formatDate, formatNumber } from "../../i18n/format";
import { useI18n } from "../../i18n/I18nProvider";
import { matchesSessionIdentity } from "../../bridge/sessionBinding";
import { useCurrentSession, type CurrentSession } from "../../state/session/currentSession";
import { HubBadge } from "../../shared/ui/primitive/HubBadge";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubCallout } from "../../shared/ui/primitive/HubCallout";
import { HubCheckbox } from "../../shared/ui/primitive/HubCheckbox";
import { HubProgress } from "../../shared/ui/primitive/HubProgress";
import { HubSelect, type SelectOption } from "../../shared/ui/overlay/HubSelect";
import { toast } from "../../shared/ui/overlay/toast";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import {
  SettingsGroup,
  SettingsLoading,
  SettingsPage,
  SettingsSaveBar, SettingsTabs } from "./SettingsPage";
import {
  UNLIMITED_CACHE_BYTES,
  cacheSizeChoices,
  contentDraftDirty,
  toDraft,
  toInput,
  type ContentSettingsDraft,
} from "./contentPolicyModel";
import { saveContentPolicyDraft } from "./contentPolicySave";
import {
  filterStorageFiles,
  selectedStorageBytes,
  storageTargetChoices,
  type StorageSort,
} from "./storageScreenModel";

type Sort = StorageSort;

export function StorageSection() {
  const session = useCurrentSession();
  return session === null ? null : <BoundStorage key={session.epoch} session={session} />;
}

function BoundStorage({ session }: { session: CurrentSession }) {
  const { messages, localeTag } = useI18n();
  const text = messages.settings;
  const confirm = useConfirm();
  const [snapshot, setSnapshot] = useState<StorageSnapshot | null>(null);
  const [content, setContent] = useState<ContentResourceSettings | null>(null);
  const [draft, setDraft] = useState<ContentSettingsDraft | null>(null);
  const [loading, setLoading] = useState(true);
  const [busy, setBusy] = useState(false);
  const [saving, setSaving] = useState(false);
  const [errorCode, setErrorCode] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [selected, setSelected] = useState<ReadonlySet<string>>(new Set());
  const [kind, setKind] = useState<StorageKind | "all">("all");
  const [scope, setScope] = useState<string>("all");
  const [sort, setSort] = useState<Sort>("date");
  const [target, setTarget] = useState<number | null>(null);
  const version = useRef(0);
  const alive = useRef(true);
  const current = () => alive.current && session.current();

  async function load(showLoading: boolean) {
    const generation = version.current + 1;
    version.current = generation;
    if (showLoading) setLoading(true);
    setErrorCode(null);
    try {
      const [next, settings] = await Promise.all([storageSnapshot(), getContentResourceSettings()]);
      if (!current() || version.current !== generation) return;
      if (!matchesSessionIdentity(settings.binding, session)) throw new Error("Storage owner changed");
      setSnapshot(next);
      setContent(settings);
      setDraft(toDraft(settings));
      setSelected(new Set());
    } catch (error) {
      if (current() && version.current === generation) setErrorCode(commandErrorCode(error));
    } finally {
      if (current() && version.current === generation) setLoading(false);
    }
  }

  useEffect(() => {
    alive.current = true;
    void load(true);
    return () => {
      alive.current = false;
      version.current += 1;
    };
  }, [session]);

  const files = useMemo(() => {
    if (snapshot === null) return [];
    return filterStorageFiles(snapshot.files, kind, scope, sort, localeTag);
  }, [snapshot, kind, scope, sort, localeTag]);

  const selectable = files.filter((file) => file.removable);
  const allVisibleSelected = selectable.length > 0 && selectable.every((file) => selected.has(file.key));
  const selectedFiles = files.filter((file) => file.removable && selected.has(file.key));
  const selectedBytes = selectedStorageBytes(selectedFiles);
  const needsLastCopyConfirmation = selectedFiles.some((file) => file.needsConfirmation);
  // What a prune in the chosen chat and kind may remove: the core's own `canDelete`.
  const prunableBytes = selectedStorageBytes(files.filter((file) => file.canDelete));
  const targetChoices = storageTargetChoices(prunableBytes);
  const chosenTarget = target !== null && targetChoices.includes(target)
    ? target
    : targetChoices[0] ?? null;
  const scroller = useRef<HTMLDivElement>(null);
  const virtualizer = useVirtualizer<HTMLDivElement, HTMLLIElement>({
    count: files.length,
    getScrollElement: () => scroller.current,
    overscan: 6,
    estimateSize: () => 72,
    getItemKey: (index) => files[index]?.key ?? index,
  });

  const size = (bytes: number) => formatBytes(bytes, localeTag, messages.common.units);
  const scopeOptions: SelectOption[] = [
    { value: "all", label: text.storageAllChats },
    ...(snapshot?.byScope ?? []).map((row) => ({ value: row.key, label: row.name })),
  ];
  const kindOptions: SelectOption[] = [
    { value: "all", label: text.storageAllKinds },
    ...STORAGE_KINDS.map((value) => ({ value, label: text.storageKinds[value] })),
  ];

  function toggle(file: StorageFile) {
    setSelected((held) => {
      const next = new Set(held);
      if (next.has(file.key)) next.delete(file.key);
      else next.add(file.key);
      return next;
    });
  }

  async function removeSelected() {
    if (busy || selectedFiles.length === 0 || !current()) return;
    setBusy(true);
    try {
      const answer = await confirm({
        title: text.storageDeleteTitle,
        description: needsLastCopyConfirmation
          ? text.storageDeleteLastCopy(selectedFiles.length, size(selectedBytes))
          : text.storageDeleteConfirm(selectedFiles.length, size(selectedBytes)),
        confirmLabel: text.storageDelete,
        tone: "danger",
        target: { key: `${session.epoch}:storage-delete`, isCurrent: current,
          invalidatedMessage: text.storageChanged },
      });
      if (answer.status !== "confirmed" || !current()) return;
      const binding = await downloadBinding(session);
      const result = await storageDelete(binding, selectedFiles.map((file) => ({
        key: file.key, name: file.name, mediaType: file.mediaType, bytes: file.bytes,
      })), needsLastCopyConfirmation);
      if (!current()) return;
      toast.show({
        tone: result.failed > 0 ? "warning" : "positive",
        title: result.failed > 0
          ? text.storageDeleteResult(result.removed, result.failed)
          : text.storageDeleted(result.removed),
      });
      await load(false);
    } catch (error) {
      if (current()) toast.show({ tone: "danger", title: text.error(commandErrorCode(error)) });
    } finally {
      if (current()) setBusy(false);
    }
  }

  async function toggleUnshare(key: string, kindOf: "file" | "chat", unshared: boolean) {
    if (busy || !current()) return;
    setBusy(true);
    try {
      await storageUnshare(kindOf, key, unshared);
      await load(false);
    } catch (error) {
      if (current()) toast.show({ tone: "danger", title: text.error(commandErrorCode(error)) });
    } finally {
      if (current()) setBusy(false);
    }
  }

  async function prune(rule: { olderThanAgeMs: number | null; targetBytes: number | null },
    description: string) {
    if (busy || !current()) return;
    setBusy(true);
    try {
      const answer = await confirm({
        title: text.storagePruneTitle,
        description,
        confirmLabel: text.storagePrune,
        tone: "danger",
        target: { key: `${session.epoch}:storage-prune`, isCurrent: current,
          invalidatedMessage: text.storageChanged },
      });
      if (answer.status !== "confirmed" || !current()) return;
      const binding = await downloadBinding(session);
      const result = await storagePrune(binding, {
        ...rule,
        scopeKey: scope === "all" ? null : scope,
        kind: kind === "all" ? null : kind,
      });
      if (!current()) return;
      toast.show({
        tone: result.failed > 0 ? "warning" : "positive",
        title: text.storagePruned(result.removed, size(result.freedBytes), result.failed),
      });
      await load(false);
    } catch (error) {
      if (current()) toast.show({ tone: "danger", title: text.error(commandErrorCode(error)) });
    } finally {
      if (current()) setBusy(false);
    }
  }

  const targetLabel = (bytes: number) => bytes === 0 ? text.storagePruneTargetNothing : size(bytes);

  async function saveLimit() {
    if (content === null || draft === null || saving || !current()) return;
    setSaving(true);
    setNotice(null);
    setErrorCode(null);
    try {
      const input = toInput(content.policyRevision, draft, content.binding);
      const updated = await saveContentPolicyDraft(input, {
        current,
        preview: (settings) => previewContentResourceSettings(settings),
        confirm: async (impact) => {
          const answer = await confirm({
            title: messages.settings.releaseCopiesTitle,
            description: messages.settings.releaseCopiesEstimate(
              impact.releaseCount,
              size(impact.releaseBytes),
            ),
            confirmLabel: messages.settings.releaseCopiesConfirm,
            tone: "danger",
            target: { key: `${session.epoch}:storage-limit`, isCurrent: current,
              invalidatedMessage: messages.settings.releaseCopiesChanged },
          });
          return answer.status === "confirmed";
        },
        save: async (captured) => {
          return updateContentResourceSettings(captured);
        },
      });
      if (!current() || updated === null) return;
      setContent(updated);
      setDraft(toDraft(updated));
      setNotice(text.storageLimitSaved);
      await load(false);
    } catch (error) {
      if (current()) setErrorCode(commandErrorCode(error));
    } finally {
      if (current()) setSaving(false);
    }
  }

  const limit = content?.maxDiskBytes ?? 0;
  const shareableLimit = limit === 0 || limit === UNLIMITED_CACHE_BYTES;

  return (
    <SettingsPage
      titleId="settings-storage-title"
      title={text.storageScreenTitle}
      description={text.storageScreenDescription}
    >
      {loading && snapshot === null && <SettingsLoading label={messages.common.loading} />}
      {errorCode !== null && snapshot === null && (
        <HubCallout tone="warning" title={text.error(errorCode)}>
          <HubButton size="sm" variant="secondary" onClick={() => void load(true)}>
            {messages.common.retry}
          </HubButton>
        </HubCallout>
      )}
      {snapshot !== null && (
        <SettingsTabs label={text.storageScreenTitle} tabs={[
        { id: "usage", label: text.storageUsageTitle, content: <>
          <SettingsGroup title={text.storageUsageTitle}
            description={text.storageUsageDescription(size(snapshot.totalBytes))}>
            <div className="storage-summary">
              <div className="storage-total">
                <strong data-type="space-title" data-numeric="">{size(snapshot.totalBytes)}</strong>
                <span data-type="caption">
                  {shareableLimit ? text.storageNoLimit : text.storageOfLimit(size(limit))}
                </span>
                {!shareableLimit && (
                  <HubProgress value={limit === 0 ? 0 : snapshot.totalBytes / limit}
                    valueText={text.storageOfLimit(size(limit))} label={text.storageUsageTitle} />
                )}
              </div>
              {snapshot.byKind.map((row) => (
                <div className="storage-kind" key={row.kind}>
                  <span data-type="row-title">{text.storageKinds[row.kind]}</span>
                  <span data-type="caption">{size(row.bytes)} · {formatNumber(row.files, localeTag, 0)}</span>
                  <HubProgress value={snapshot.totalBytes === 0 ? 0 : row.bytes / snapshot.totalBytes}
                    label={text.storageKinds[row.kind]} valueText={size(row.bytes)} />
                </div>
              ))}
              {snapshot.partial && <p data-type="caption">{text.storagePartial}</p>}
            </div>
            <div className="storage-chats" aria-label={text.storageByChat}>
              {snapshot.byScope.map((row) => {
                const unshared = snapshot.unsharedScopes.includes(row.key);
                return (
                  <div className="storage-chat" key={row.key}>
                    <div>
                      <bdi data-type="row-title">{row.name}</bdi>
                      <span data-type="caption">{size(row.bytes)} · {formatNumber(row.files, localeTag, 0)}</span>
                    </div>
                    <HubButton size="sm" variant="ghost"
                      icon={unshared ? <Undo2 /> : <ShieldCheck />}
                      disabled={busy || row.key === "device"}
                      onClick={() => void toggleUnshare(row.key, "chat", !unshared)}>
                      {unshared ? text.storageResumeSharing : text.storageStopSharing}
                    </HubButton>
                  </div>
                );
              })}
            </div>
          </SettingsGroup>

        </> },
        { id: "files", label: text.storageFilesTitle, content: <>
          <SettingsGroup title={text.storageFilesTitle}
            description={text.storageFilesDescription(files.length)}>
            <div className="storage-toolbar">
              <HubSelect label={text.storageFilterKind} labelVisibility="hidden" width="match"
                value={kind} onValueChange={(value) => setKind(value as StorageKind | "all")}
                options={kindOptions} placeholder={text.storageFilterKind} />
              <HubSelect label={text.storageFilterChat} labelVisibility="hidden" width="match"
                value={scope} onValueChange={setScope} options={scopeOptions}
                placeholder={text.storageFilterChat} />
              <HubSelect label={text.storageSort} labelVisibility="hidden" width="match"
                value={sort} onValueChange={(value) => setSort(value as Sort)}
                options={[
                  { value: "date", label: text.storageSortDate },
                  { value: "size", label: text.storageSortSize },
                  { value: "name", label: text.storageSortName },
                ]} placeholder={text.storageSort} />
              <HubCheckbox size={16} checked={allVisibleSelected}
                onCheckedChange={(checked) => setSelected(checked ? new Set(selectable.map((file) => file.key)) : new Set())}
                label={<span className="hub-visually-hidden">{text.storageSelectAll}</span>} />
              <HubButton size="sm" variant="secondary" icon={<Trash2 />}
                disabled={busy || selectedFiles.length === 0} onClick={() => void removeSelected()}>
                {text.storageDeleteSelected(selectedFiles.length)}
              </HubButton>
            </div>
            {files.length === 0
              ? <p className="storage-empty" data-type="caption">{text.storageEmpty}</p>
              : <div className="storage-scroller" ref={scroller}>
                <ul className="storage-files" style={{ height: virtualizer.getTotalSize() }}>
                  {virtualizer.getVirtualItems().map((item) => {
                    const file = files[item.index]!;
                    return (
                      <li key={item.key} data-index={item.index} ref={virtualizer.measureElement}
                        className="storage-file" style={{ transform: `translateY(${item.start}px)` }}>
                        <HubCheckbox size={16} checked={selected.has(file.key)}
                          disabled={!file.removable}
                          onCheckedChange={() => toggle(file)}
                          label={<span className="hub-visually-hidden">{text.storageSelectFile(file.name)}</span>} />
                        <div className="storage-file-text">
                          <bdi data-type="row-title">{file.name}</bdi>
                          <span data-type="caption">
                            {file.chat} · {size(file.bytes)} · {formatDate(file.dateMs, localeTag)}
                          </span>
                          <span className="storage-badges">
                            {file.ownUpload && <HubBadge kind="label" tone="positive" size="xs" value={text.storageOwnUpload} />}
                            {file.lastKnownHolder && <HubBadge kind="label" tone="warning" size="xs" value={text.storageLastCopy} />}
                            {file.unshared && <HubBadge kind="label" tone="neutral" size="xs" value={text.storageUnshared} />}
                          </span>
                        </div>
                        <HubButton size="sm" variant="ghost"
                          icon={file.unshared ? <Undo2 /> : <ShieldCheck />}
                          disabled={busy}
                          onClick={() => void toggleUnshare(file.key, "file", !file.unshared)}>
                          {file.unshared ? text.storageResumeSharing : text.storageStopSharing}
                        </HubButton>
                      </li>
                    );
                  })}
                </ul>
              </div>}
          </SettingsGroup>

          {snapshot.yapps.length > 0 && (
            <SettingsGroup title={text.storageYappsTitle} description={text.storageYappsDescription}>
              {snapshot.yapps.map((yapp) => (
                <div className="storage-yapp" key={yapp.instance}>
                  <div>
                    <bdi data-type="row-title">{yapp.name}</bdi>
                    <span data-type="caption">{yapp.chat} · {size(yapp.bytes)} / {size(yapp.effectiveQuotaBytes)}</span>
                  </div>
                  <HubProgress value={yapp.effectiveQuotaBytes === 0 ? 0 : yapp.bytes / yapp.effectiveQuotaBytes}
                    label={yapp.name} valueText={size(yapp.bytes)} />
                </div>
              ))}
            </SettingsGroup>
          )}

        </> },
        { id: "limits", label: messages.settings.tabLimits, content: <>
          <form className="storage-limit" aria-busy={saving || undefined}
            onSubmit={(event) => { event.preventDefault(); void saveLimit(); }}>
            <SettingsGroup title={text.storageLimitTitle} description={text.storageLimitDescription}>
              <HubSelect label={text.storageLimit} labelVisibility="hidden" width="match"
                value={String(draft?.maxDiskBytes ?? limit)}
                onValueChange={(value) => draft !== null && setDraft({ ...draft, maxDiskBytes: Number(value) })}
                options={cacheSizeChoices(draft?.maxDiskBytes ?? limit).map((bytes) => ({
                  value: String(bytes),
                  label: bytes === 0 ? text.cacheSizeNone
                    : bytes === UNLIMITED_CACHE_BYTES ? text.cacheSizeUnlimited
                      : size(bytes),
                }))} placeholder={text.storageLimit} disabled={saving || draft === null} />
              <SettingsSaveBar
                dirty={content !== null && draft !== null && contentDraftDirty(content, draft)}
                busy={saving}
                label={messages.common.save}
                icon={<Save aria-hidden="true" size={16} />}
                onDiscard={() => content !== null && setDraft(toDraft(content))}
                feedback={notice !== null ? {
                  id: `storage:${content?.policyRevision ?? 0}`,
                  tone: "success",
                  message: notice,
                } : errorCode !== null ? {
                  id: `storage-error:${errorCode}`,
                  tone: "error",
                  message: text.error(errorCode),
                } : null}
              />
            </SettingsGroup>
          </form>

          <SettingsGroup title={text.storagePruneTitle} description={text.storagePruneDescription}>
            <div className="storage-prune-actions">
              {[30 * 86_400_000, 90 * 86_400_000, 365 * 86_400_000].map((age) => (
                <HubButton key={age} size="sm" variant="secondary" icon={<Trash2 />}
                  disabled={busy} onClick={() => void prune({ olderThanAgeMs: age, targetBytes: null },
                    text.storagePruneConfirm(text.storagePruneAges[age] ?? ""))}>
                  {text.storagePruneAge(text.storagePruneAges[age] ?? "")}
                </HubButton>
              ))}
            </div>
            <div className="storage-prune-actions">
              <HubSelect label={text.storagePruneTarget} labelVisibility="hidden" width="match"
                value={chosenTarget === null ? "" : String(chosenTarget)}
                onValueChange={(value) => setTarget(Number(value))}
                options={targetChoices.map((bytes) => ({ value: String(bytes), label: targetLabel(bytes) }))}
                placeholder={text.storagePruneTarget} disabled={busy || chosenTarget === null} />
              <HubButton size="sm" variant="secondary" icon={<Trash2 />}
                disabled={busy || chosenTarget === null}
                onClick={() => {
                  if (chosenTarget === null) return;
                  void prune({ olderThanAgeMs: null, targetBytes: chosenTarget },
                    text.storagePruneTargetConfirm(size(chosenTarget)));
                }}>
                {text.storagePruneToSize}
              </HubButton>
            </div>
            <p data-type="caption">{text.storagePruneTargetDescription(size(prunableBytes))}</p>
          </SettingsGroup>
        </> },
        ]} />
      )}
    </SettingsPage>
  );
}
