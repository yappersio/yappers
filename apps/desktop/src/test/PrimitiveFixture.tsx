/**
 * The `gallery-primitives` page (hub-rebuild-plan.md 6.3, plan 7.3 step 6):
 * every primitive from design-system 6.7 to 6.45, live and interactive, in
 * the current look. P0's harness mounts this directly for `gallery-primitives`
 * (`src/dev/previewBackend.ts`); `gallery-overlays`, `-art` and `-composites`
 * mount P1C's, P1D's and P1E's own section files, not this one. A gallery
 * page has no catalog of its own: fixture copy lives in the `COPY` object
 * below in both locales; shared primitive strings come from `messages.ui`
 * and `messages.common`. The "Compatibility" cells render the pre-rebuild
 * call shapes (a raw input inside `HubField`, icon-plus-text button
 * children, legacy skeleton and avatar sizes) so their look stays checked.
 */

import { Mic, Minus, Paperclip, Plus, Save, Search } from "lucide-react";
import { AlertIcon } from "../shared/ui/icons/HubIcons";
import { useEffect, useRef, useState, type CSSProperties, type ReactNode } from "react";
import { MemoryRouter } from "react-router";

import { useI18n } from "../i18n/I18nProvider";
import type { Locale } from "../i18n/types";
import { HubAccordion } from "../shared/ui/primitive/HubAccordion";
import { HubAvatar } from "../shared/ui/primitive/HubAvatar";
import { HubBadge } from "../shared/ui/primitive/HubBadge";
import { HubButton, HubIconButton, type HubButtonState } from "../shared/ui/primitive/HubButton";
import { HubCallout } from "../shared/ui/primitive/HubCallout";
import { HubCheckbox, HubCheckboxGroup, type HubCheckboxChecked } from "../shared/ui/primitive/HubCheckbox";
import { HubChoiceCards } from "../shared/ui/primitive/HubChoiceCards";
import { HubCopyField } from "../shared/ui/primitive/HubCopyField";
import { HubDisclosure } from "../shared/ui/primitive/HubDisclosure";
import { HubDivider } from "../shared/ui/primitive/HubDivider";
import { HubEmptyState } from "../shared/ui/primitive/HubEmptyState";
import { HubField, HubFieldGroup } from "../shared/ui/primitive/HubField";
import { HubFileTrigger } from "../shared/ui/primitive/HubFileTrigger";
import { HubKbd } from "../shared/ui/primitive/HubKbd";
import { HubLink } from "../shared/ui/primitive/HubLink";
import { HubListRow } from "../shared/ui/primitive/HubListRow";
import { useLiveAnnouncer } from "../shared/ui/primitive/HubLiveRegion";
import { HubLiveRegion } from "../shared/ui/primitive/HubLiveRegion";
import { HubMeter } from "../shared/ui/primitive/HubMeter";
import { HubNavItem } from "../shared/ui/primitive/HubNavItem";
import { HubNumberField } from "../shared/ui/primitive/HubNumberField";
import { HubProgress } from "../shared/ui/primitive/HubProgress";
import { HubQrFrame } from "../shared/ui/primitive/HubQrFrame";
import { HubRadioGroup } from "../shared/ui/primitive/HubRadioGroup";
import { HubSearchField } from "../shared/ui/primitive/HubSearchField";
import { HubSecretField } from "../shared/ui/primitive/HubSecretField";
import { HubSegmented } from "../shared/ui/primitive/HubSegmented";
import { HubShortcutRecorder } from "../shared/ui/primitive/HubShortcutRecorder";
import { HubSkeleton, HubSkeletonGroup } from "../shared/ui/primitive/HubSkeleton";
import { HubSlider } from "../shared/ui/primitive/HubSlider";
import { HubSpinner } from "../shared/ui/primitive/HubSpinner";
import { HubStatus } from "../shared/ui/primitive/HubStatus";
import { HubStepper, type HubStepperStep } from "../shared/ui/primitive/HubStepper";
import { HubSurface } from "../shared/ui/primitive/HubSurface";
import { HubSwitch } from "../shared/ui/primitive/HubSwitch";
import { HubTabs } from "../shared/ui/primitive/HubTabs";
import { HubTextArea } from "../shared/ui/primitive/HubTextArea";
import { HubTextField } from "../shared/ui/primitive/HubTextField";
import { HubTimer } from "../shared/ui/primitive/HubTimer";
import { HubToolbar } from "../shared/ui/primitive/HubToolbar";
import "./primitiveFixture.css";

/** How long the gallery's simulated persisted toggles stay busy. */
const SIMULATED_ROUND_TRIP_MS = 1500;

const COPY = {
  en: {
    title: "Primitives",
    detail: "Every design-system 6.7-6.45 component, live and interactive.",
    announceDemo: "Announce a live message",
    announced: "Joined Lounge",
    buttons: "Buttons",
    buttonStates: "Button states",
    primary: "Primary",
    secondary: "Secondary",
    ghost: "Ghost",
    danger: "Danger",
    link: "Link",
    busy: "Busy",
    done: "Done",
    failed: "Failed",
    save: "Save",
    saving: "Saving",
    saved: "Saved",
    cycleState: "Cycle the state",
    toggle: "Toggle me",
    iconOnly: "Inspect",
    withBadge: "Notifications",
    internalLink: "Go to Spaces",
    fields: "Fields",
    displayName: "Display name",
    displayNameHint: "Other members see this name in every Space you join, next to your messages and in the member list.",
    about: "About",
    aboutError: "This field is required.",
    seedWords: "Seed words",
    bio: "Bio",
    volume: "Volume",
    search: "Search",
    density: "Density",
    compatibility: "Compatibility",
    legacyName: "Space name",
    legacyNameHint: "A raw input passed straight into HubField.",
    legacyNotes: "Notes",
    resetDraft: "Reset draft",
    choices: "Choices and toggles",
    notifications: "Notifications",
    notifyAll: "All",
    notifyMentions: "Mentions only",
    theme: "Theme",
    light: "Light",
    dark: "Dark",
    pushToTalk: "Push to talk",
    pushToTalkDesc: "Hold the key to transmit.",
    globalPtt: "Global push-to-talk",
    globalPttDesc: "Works while Yappers is in the background.",
    threshold: "Voice-activity threshold",
    comfortable: "Comfortable",
    compact: "Compact",
    experience: "Experience",
    skyLabel: "Open Sky",
    skyDesc: "Bright and calm",
    nightLabel: "Night Transit",
    nightDesc: "Neon and dark",
    lensLabel: "Aperture",
    lensDesc: "Quiet and precise",
    dayTag: "Day",
    nightTag: "Night",
    settingsTabs: "Settings",
    profile: "Profile",
    privacy: "Privacy",
    canvasOne: "Notes",
    canvasTwo: "Budget",
    panelAction: "Edit profile",
    display: "Display and content",
    unread: "Unread count",
    label: "Role",
    shortcutHint: "Command palette",
    dividerLabel: "Today",
    channelRow: "general",
    navHome: "Home",
    avatars: "Avatars",
    surfaces: "Surfaces",
    surfaceBody: "A solid content surface.",
    feedback: "Feedback and status",
    loadingRegion: "Loading recent activity",
    emptyTitle: "No pending requests",
    emptyDetail: "New friend requests appear here.",
    connected: "Connected",
    reconnecting: "Reconnecting",
    degraded: "Delivery unclear",
    offline: "Offline",
    retry: "Retry",
    cycleStatus: "Change the status",
    sessionTime: "Session time",
    utility: "Utility",
    inviteLink: "Invite link",
    deviceId: "Device id",
    qrLabel: "Join Tokyo Crew",
    onboardingSteps: "Onboarding steps",
    stepAccount: "Account",
    stepProfile: "Profile",
    stepDone: "Finish",
    attach: "Attach a file",
    messageToolbar: "Message actions",
    reply: "Reply",
    edit: "Edit",
    more: "More",
    advanced: "Advanced options",
    advancedBody: "Rarely used settings live here.",
    accordionA: "Notifications",
    accordionADetail: "Choose when Yappers notifies you.",
    accordionB: "Privacy",
    accordionBDetail: "Control what others can see.",
    pttKey: "Push-to-talk key",
  },
  tr: {
    title: "Temel bileşenler",
    detail: "design-system 6.7-6.45 arasındaki her bileşen, canlı ve etkileşimli.",
    announceDemo: "Canlı bir mesaj duyur",
    announced: "Lounge'a katıldınız",
    buttons: "Butonlar",
    buttonStates: "Buton durumları",
    primary: "Birincil",
    secondary: "İkincil",
    ghost: "Hayalet",
    danger: "Tehlike",
    link: "Bağlantı",
    busy: "Meşgul",
    done: "Tamamlandı",
    failed: "Başarısız",
    save: "Kaydet",
    saving: "Kaydediliyor",
    saved: "Kaydedildi",
    cycleState: "Durumu değiştir",
    toggle: "Bana bas",
    iconOnly: "İncele",
    withBadge: "Bildirimler",
    internalLink: "Alanlara git",
    fields: "Alanlar",
    displayName: "Görünen ad",
    displayNameHint: "Diğer üyeler bu adı katıldığınız her Alanda, mesajlarınızın yanında ve üye listesinde görür.",
    about: "Hakkında",
    aboutError: "Bu alan gereklidir.",
    seedWords: "Tohum kelimeleri",
    bio: "Biyografi",
    volume: "Ses düzeyi",
    search: "Ara",
    density: "Yoğunluk",
    compatibility: "Uyumluluk",
    legacyName: "Alan adı",
    legacyNameHint: "HubField'a doğrudan verilen ham bir giriş.",
    legacyNotes: "Notlar",
    resetDraft: "Taslağı sıfırla",
    choices: "Seçimler ve anahtarlar",
    notifications: "Bildirimler",
    notifyAll: "Tümü",
    notifyMentions: "Yalnızca bahsedilenler",
    theme: "Tema",
    light: "Açık",
    dark: "Koyu",
    pushToTalk: "Bas konuş",
    pushToTalkDesc: "İletmek için tuşu basılı tutun.",
    globalPtt: "Genel bas konuş",
    globalPttDesc: "Yappers arka plandayken de çalışır.",
    threshold: "Ses etkinliği eşiği",
    comfortable: "Rahat",
    compact: "Sıkı",
    experience: "Deneyim",
    skyLabel: "Açık Gökyüzü",
    skyDesc: "Parlak ve sakin",
    nightLabel: "Gece Treni",
    nightDesc: "Neon ve koyu",
    lensLabel: "Diyafram",
    lensDesc: "Sessiz ve kesin",
    dayTag: "Gündüz",
    nightTag: "Gece",
    settingsTabs: "Ayarlar",
    profile: "Profil",
    privacy: "Gizlilik",
    canvasOne: "Notlar",
    canvasTwo: "Bütçe",
    panelAction: "Profili düzenle",
    display: "Görünüm ve içerik",
    unread: "Okunmamış sayısı",
    label: "Rol",
    shortcutHint: "Komut paleti",
    dividerLabel: "Bugün",
    channelRow: "genel",
    navHome: "Ana sayfa",
    avatars: "Avatarlar",
    surfaces: "Yüzeyler",
    surfaceBody: "Sabit bir içerik yüzeyi.",
    feedback: "Geri bildirim ve durum",
    loadingRegion: "Son etkinlik yükleniyor",
    emptyTitle: "Bekleyen istek yok",
    emptyDetail: "Yeni arkadaşlık istekleri burada görünür.",
    connected: "Bağlı",
    reconnecting: "Yeniden bağlanıyor",
    degraded: "Teslim durumu belirsiz",
    offline: "Çevrimdışı",
    retry: "Yeniden dene",
    cycleStatus: "Durumu değiştir",
    sessionTime: "Oturum süresi",
    utility: "Yardımcı",
    inviteLink: "Davet bağlantısı",
    deviceId: "Cihaz kimliği",
    qrLabel: "Tokyo Crew'a katıl",
    onboardingSteps: "Başlangıç adımları",
    stepAccount: "Hesap",
    stepProfile: "Profil",
    stepDone: "Bitiş",
    attach: "Dosya ekle",
    messageToolbar: "Mesaj eylemleri",
    reply: "Yanıtla",
    edit: "Düzenle",
    more: "Daha fazla",
    advanced: "Gelişmiş seçenekler",
    advancedBody: "Nadiren kullanılan ayarlar burada.",
    accordionA: "Bildirimler",
    accordionADetail: "Yappers'ın sizi ne zaman bilgilendireceğini seçin.",
    accordionB: "Gizlilik",
    accordionBDetail: "Başkalarının neleri görebileceğini denetleyin.",
    pttKey: "Bas konuş tuşu",
  },
} as const satisfies Record<Locale, Record<string, string>>;

type Copy = (typeof COPY)[Locale];

const page: CSSProperties = {
  display: "grid",
  gap: "var(--hub-space-8)",
  padding: "var(--hub-space-6)",
  color: "var(--hub-text-body)",
};

const grid: CSSProperties = {
  display: "grid",
  gridTemplateColumns: "repeat(auto-fill, minmax(300px, 1fr))",
  alignItems: "start",
  gap: "var(--hub-space-4)",
};

const cell: CSSProperties = {
  display: "grid",
  alignContent: "start",
  gap: "var(--hub-space-3)",
  minWidth: 0,
  padding: "var(--hub-space-4)",
  borderRadius: "var(--hub-radius-lg)",
  background: "var(--hub-surface-reading-solid)",
  boxShadow: "var(--hub-shadow-raised)",
};

const row: CSSProperties = { display: "flex", flexWrap: "wrap", alignItems: "center", gap: "var(--hub-space-2)" };

function Section({ title, children }: { title: string; children: ReactNode }) {
  return (
    <section style={{ display: "grid", gap: "var(--hub-space-3)" }} aria-label={title}>
      <h2 data-type="page-title" style={{ color: "var(--hub-text-primary)" }}>
        {title}
      </h2>
      <div style={grid}>{children}</div>
    </section>
  );
}

function Cell({ title, wide = false, children }: { title: string; wide?: boolean; children: ReactNode }) {
  return (
    <section style={{ ...cell, gridColumn: wide ? "span 2" : undefined }} aria-label={title}>
      <h3 data-type="section-label" style={{ color: "var(--hub-text-secondary)" }}>
        {title}
      </h3>
      {children}
    </section>
  );
}

export function PrimitiveFixture() {
  const { locale, messages } = useI18n();
  const copy = COPY[locale];
  return (
    <HubLiveRegion>
      <div style={page} data-testid="gallery-primitives">
        <header style={{ display: "grid", gap: "var(--hub-space-1)" }}>
          <h1 data-type="display" style={{ color: "var(--hub-text-primary)" }}>
            {copy.title}
          </h1>
          <p style={{ color: "var(--hub-text-secondary)" }}>{copy.detail}</p>
          <AnnounceDemo copy={copy} />
        </header>
        <ButtonsSection copy={copy} />
        <FieldsSection copy={copy} messages={messages} />
        <ChoicesSection copy={copy} messages={messages} />
        <DisplaySection copy={copy} />
        <FeedbackSection copy={copy} />
        <UtilitySection copy={copy} messages={messages} />
      </div>
    </HubLiveRegion>
  );
}

function AnnounceDemo({ copy }: { copy: Copy }) {
  const announce = useLiveAnnouncer();
  return (
    <HubButton size="sm" variant="ghost" onClick={() => announce(copy.announced, "polite")}>
      {copy.announceDemo}
    </HubButton>
  );
}

type Messages = ReturnType<typeof useI18n>["messages"];

const BUTTON_STATES: readonly HubButtonState[] = ["idle", "busy", "done", "failed"];

function ButtonsSection({ copy }: { copy: Copy }) {
  const [pressed, setPressed] = useState(false);
  const [stateIndex, setStateIndex] = useState(0);
  const cycled = BUTTON_STATES[stateIndex];
  return (
    <Section title={copy.buttons}>
      <Cell title={copy.buttons} wide>
        <div style={row}>
          <HubButton variant="primary">{copy.primary}</HubButton>
          <HubButton variant="secondary">{copy.secondary}</HubButton>
          <HubButton variant="ghost">{copy.ghost}</HubButton>
          <HubButton variant="danger">{copy.danger}</HubButton>
          <HubButton variant="link">{copy.link}</HubButton>
        </div>
        <div style={row}>
          <HubButton state="busy" busyLabel={copy.busy}>
            {copy.primary}
          </HubButton>
          <HubButton state="done" doneLabel={copy.done}>
            {copy.primary}
          </HubButton>
          <HubButton state="failed">{copy.failed}</HubButton>
          <HubButton pressed={pressed} onClick={() => setPressed((value) => !value)}>
            {copy.toggle}
          </HubButton>
          <HubButton icon={<Search aria-hidden="true" size={16} />}>{copy.search}</HubButton>
        </div>
        <div style={row}>
          <HubIconButton label={copy.iconOnly}>
            <Search aria-hidden="true" size={16} />
          </HubIconButton>
          <HubIconButton label={copy.withBadge} badge={<HubBadge kind="attention" value={3} />}>
            <Mic aria-hidden="true" size={16} />
          </HubIconButton>
          <MemoryRouter>
            <HubLink to="/spaces">{copy.internalLink}</HubLink>
          </MemoryRouter>
        </div>
      </Cell>
      <Cell title={copy.buttonStates} wide>
        {/* One label in all four states: the box never changes (6.7, 8.1). */}
        <div style={row} data-testid="button-states">
          {BUTTON_STATES.map((state) => (
            <HubButton key={state} state={state} data-state-demo={state}>
              {copy.save}
            </HubButton>
          ))}
          <HubButton variant="primary" state={cycled} busyLabel={copy.saving} doneLabel={copy.saved} data-testid="cycled">
            {copy.save}
          </HubButton>
          <HubButton variant="ghost" size="sm" onClick={() => setStateIndex((index) => (index + 1) % BUTTON_STATES.length)}>
            {copy.cycleState}
          </HubButton>
        </div>
      </Cell>
    </Section>
  );
}

function FieldsSection({ copy, messages }: { copy: Copy; messages: Messages }) {
  const [name, setName] = useState("Deniz");
  const [about, setAbout] = useState("");
  const [bio, setBio] = useState("Planning the next trip.");
  const [volume, setVolume] = useState(64);
  const [search, setSearch] = useState("");
  const [revealed, setRevealed] = useState(false);
  const [density, setDensity] = useState("comfortable");
  const [legacyName, setLegacyName] = useState("Tokyo Crew");
  return (
    <Section title={copy.fields}>
      <Cell title={copy.displayName} wide>
        <HubFieldGroup>
          <HubField label={copy.displayName} description={copy.displayNameHint}>
            <HubTextField value={name} onChange={(event) => setName(event.target.value)} />
          </HubField>
          <HubField label={copy.about} error={about.length === 0 ? copy.aboutError : null} required>
            <HubTextField value={about} onChange={(event) => setAbout(event.target.value)} />
          </HubField>
        </HubFieldGroup>
      </Cell>
      <Cell title={copy.seedWords}>
        <HubField label={copy.seedWords}>
          <HubSecretField
            revealLabel={messages.ui.secretField.reveal}
            revealed={revealed}
            onRevealedChange={setRevealed}
            defaultValue="orbit velvet canyon"
          />
        </HubField>
      </Cell>
      <Cell title={copy.bio}>
        <HubField label={copy.bio} counter={`${bio.length}/280`}>
          <HubTextArea rowsMin={2} rowsMax={6} value={bio} onChange={(event) => setBio(event.target.value)} />
        </HubField>
      </Cell>
      <Cell title={copy.volume}>
        <HubField label={copy.volume}>
          <HubNumberField
            value={volume}
            min={0}
            max={100}
            step={5}
            unit="%"
            onCommit={setVolume}
            decrementLabel={messages.ui.numberField.decrement}
            incrementLabel={messages.ui.numberField.increment}
            rangeMessage={messages.ui.numberField.range(0, 100)}
          />
        </HubField>
      </Cell>
      <Cell title={copy.search}>
        <HubSearchField
          value={search}
          onValueChange={setSearch}
          clearLabel={messages.ui.searchField.clear}
          resultCountLabel={search.length > 0 ? messages.ui.searchField.resultCount(3) : undefined}
          placeholder={copy.search}
          label={copy.search}
          shortcut={{ keys: ["Ctrl", "K"], ariaKeyShortcuts: "Control+K" }}
        />
        <HubField label={copy.density}>
          <HubSegmented
            value={density}
            onValueChange={setDensity}
            options={[
              { value: "comfortable", label: copy.comfortable },
              { value: "compact", label: copy.compact },
            ]}
          />
        </HubField>
      </Cell>
      <Cell title={copy.compatibility} wide>
        {/* Pre-rebuild call shapes (guards/deprecations.ts): raw native children. */}
        <HubFieldGroup>
          <HubField label={copy.legacyName} hint={copy.legacyNameHint}>
            <input value={legacyName} onChange={(event) => setLegacyName(event.target.value)} data-testid="legacy-input" />
          </HubField>
          <HubField label={copy.legacyNotes}>
            <textarea defaultValue={copy.surfaceBody} data-testid="legacy-textarea" />
          </HubField>
        </HubFieldGroup>
        <div style={row}>
          <HubButton variant="quiet" size="compact" data-testid="legacy-icon-button">
            <Save aria-hidden="true" size={15} /> {copy.resetDraft}
          </HubButton>
          <HubButton busy>{copy.save}</HubButton>
        </div>
      </Cell>
    </Section>
  );
}

/** A simulated persisted toggle: busy for a round trip, then the store settles it. */
function useSimulatedPersist(initial: boolean): [boolean, boolean, (next: boolean) => void] {
  const [value, setValue] = useState(initial);
  const [busy, setBusy] = useState(false);
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null);
  useEffect(
    () => () => {
      if (timer.current !== null) clearTimeout(timer.current);
    },
    [],
  );
  const change = (next: boolean) => {
    setBusy(true);
    timer.current = setTimeout(() => {
      timer.current = null;
      setBusy(false);
      setValue(next);
    }, SIMULATED_ROUND_TRIP_MS);
  };
  return [value, busy, change];
}

function ChoicesSection({ copy, messages }: { copy: Copy; messages: Messages }) {
  const [notifyAll, setNotifyAll] = useState<HubCheckboxChecked>(true);
  const [notifyMentions, setNotifyMentions] = useState<HubCheckboxChecked>("indeterminate");
  const [theme, setTheme] = useState("dark");
  const [ptt, setPtt] = useState(true);
  const [globalPtt, globalPttBusy, setGlobalPtt] = useSimulatedPersist(false);
  const [threshold, setThreshold] = useState(0.4);
  const [density, setDensity] = useState("comfortable");
  const [experience, setExperience] = useState("sky");
  const [tab, setTab] = useState("profile");
  return (
    <Section title={copy.choices}>
      <Cell title={copy.notifications}>
        <HubCheckboxGroup legend={copy.notifications}>
          <HubCheckbox checked={notifyAll} onCheckedChange={setNotifyAll} label={copy.notifyAll} />
          <HubCheckbox checked={notifyMentions} onCheckedChange={setNotifyMentions} label={copy.notifyMentions} />
        </HubCheckboxGroup>
      </Cell>
      <Cell title={copy.theme}>
        <HubRadioGroup
          legend={copy.theme}
          value={theme}
          onValueChange={setTheme}
          options={[
            { value: "light", label: copy.light },
            { value: "dark", label: copy.dark },
          ]}
        />
      </Cell>
      <Cell title={copy.pushToTalk}>
        <HubSwitch checked={ptt} onCheckedChange={setPtt} label={copy.pushToTalk} description={copy.pushToTalkDesc} />
        <HubSwitch
          checked={globalPtt}
          busy={globalPttBusy}
          onCheckedChange={setGlobalPtt}
          label={copy.globalPtt}
          description={copy.globalPttDesc}
        />
        <HubSlider
          value={threshold}
          min={0}
          max={1}
          step={0.01}
          label={copy.threshold}
          meter={0.62}
          format={(v) => `${Math.round(v * 100)}%`}
          onValueChange={setThreshold}
        />
      </Cell>
      <Cell title={copy.density}>
        <HubSegmented
          label={copy.density}
          value={density}
          onValueChange={setDensity}
          options={[
            { value: "comfortable", label: copy.comfortable },
            { value: "compact", label: copy.compact },
          ]}
        />
      </Cell>
      <Cell title={copy.experience} wide>
        <HubChoiceCards
          legend={copy.experience}
          value={experience}
          onValueChange={setExperience}
          options={[
            { value: "sky", label: copy.skyLabel, description: copy.skyDesc, tag: copy.dayTag },
            { value: "night", label: copy.nightLabel, description: copy.nightDesc, tag: copy.nightTag },
            { value: "lens", label: copy.lensLabel, description: copy.lensDesc },
          ]}
        />
      </Cell>
      <Cell title={copy.settingsTabs} wide>
        <HubTabs
          label={copy.settingsTabs}
          value={tab}
          onValueChange={setTab}
          closeLabel={messages.ui.tabs.close}
          items={[
            {
              id: "profile",
              label: copy.profile,
              content: (
                <HubButton size="sm" variant="secondary">
                  {copy.panelAction}
                </HubButton>
              ),
            },
            { id: "privacy", label: copy.privacy, content: <p data-type="body">{copy.privacy}</p> },
            { id: "canvas-1", label: copy.canvasOne, closable: true, content: <p data-type="body">{copy.canvasOne}</p> },
            { id: "canvas-2", label: copy.canvasTwo, closable: true, content: <p data-type="body">{copy.canvasTwo}</p> },
          ]}
          onClose={() => undefined}
        />
      </Cell>
    </Section>
  );
}

const STATUS_SET = ["connected", "reconnecting", "offline"] as const;

function DisplaySection({ copy }: { copy: Copy }) {
  const [statusIndex, setStatusIndex] = useState(0);
  const status = STATUS_SET[statusIndex];
  const statusLabels = [copy.connected, copy.reconnecting, copy.offline];
  return (
    <Section title={copy.display}>
      <Cell title={copy.unread}>
        <div style={row}>
          <HubBadge kind="count" value={9} />
          <HubBadge kind="count" value={10} />
          <HubBadge kind="attention" value={128} format={(v) => (v > 99 ? "99+" : String(v))} />
          <HubBadge kind="dot" />
          <HubBadge kind="label" value={copy.label} emphasis="outline" />
        </div>
        <div style={row}>
          <HubKbd keys={["Ctrl", "K"]} />
          <span data-type="caption" style={{ color: "var(--hub-text-tertiary)" }}>
            {copy.shortcutHint}
          </span>
        </div>
      </Cell>
      <Cell title={copy.channelRow}>
        <HubDivider variant="date" label={copy.dividerLabel} />
        <HubListRow label={`# ${copy.channelRow}`} meta={<HubBadge kind="count" value={5} />} selected current />
        <MemoryRouter>
          <HubNavItem to="/home" label={copy.navHome} />
        </MemoryRouter>
        <HubDivider />
      </Cell>
      <Cell title={copy.avatars} wide>
        <div style={row}>
          <HubAvatar name="Ada Lovelace" size="sm" />
          <HubAvatar name="Şule Yıldırım" size="md" speaking />
          <HubAvatar name="Aiko Tanaka" size="lg" flags={{ muted: true }} />
          <HubAvatar name="Deniz" size="xl" stage speaking />
          <HubAvatar name="" size="md" standalone={false} />
          {/* Legacy sizes keep their 36, 44 and 48 px boxes. */}
          <HubAvatar name="Mert" size="compact" />
          <HubAvatar name="Elif" size="default" />
          <HubAvatar name="Kaan" size="large" />
        </div>
      </Cell>
      <Cell title={copy.connected}>
        <div style={row}>
          <HubStatus
            variant={status === "connected" ? "success" : status === "reconnecting" ? "pending" : "offline"}
            labels={statusLabels}
            data-testid="status-cycled"
          >
            {statusLabels[statusIndex]}
          </HubStatus>
          <HubButton size="sm" variant="ghost" onClick={() => setStatusIndex((index) => (index + 1) % STATUS_SET.length)}>
            {copy.cycleStatus}
          </HubButton>
        </div>
      </Cell>
      <Cell title={copy.surfaces} wide>
        <div style={row}>
          <HubSurface material="solid" style={{ padding: "var(--hub-space-3)" }}>
            {copy.surfaceBody}
          </HubSurface>
          <HubSurface material="raised" style={{ padding: "var(--hub-space-3)" }}>
            {copy.surfaceBody}
          </HubSurface>
          <HubSurface material="glass" style={{ padding: "var(--hub-space-3)" }}>
            {copy.surfaceBody}
          </HubSurface>
        </div>
      </Cell>
    </Section>
  );
}

function FeedbackSection({ copy }: { copy: Copy }) {
  const steps: HubStepperStep[] = [
    { id: "account", label: copy.stepAccount, status: "done" },
    { id: "profile", label: copy.stepProfile, status: "current" },
    { id: "done", label: copy.stepDone, status: "upcoming" },
  ];
  return (
    <Section title={copy.feedback}>
      <Cell title={copy.feedback}>
        <HubSkeletonGroup label={copy.loadingRegion}>
          <div style={{ display: "flex", gap: "var(--hub-space-2)", alignItems: "center" }}>
            <HubSkeleton shape="circle" />
            <div style={{ display: "grid", gap: "var(--hub-space-1)", flex: 1 }}>
              <HubSkeleton shape="line" width="medium" />
              <HubSkeleton shape="line" width="long" />
            </div>
          </div>
          {/* Legacy shapes keep their geometry. */}
          <HubSkeleton shape="panel" />
        </HubSkeletonGroup>
      </Cell>
      <Cell title={copy.emptyTitle}>
        <HubEmptyState kind="no-requests" size="inline" title={copy.emptyTitle} description={copy.emptyDetail} />
      </Cell>
      <Cell title={copy.offline}>
        <div style={{ display: "grid", gap: "var(--hub-space-2)" }}>
          <HubStatus variant="success">{copy.connected}</HubStatus>
          <HubStatus variant="warning">{copy.degraded}</HubStatus>
          <HubStatus variant="offline" action={<HubButton size="sm" variant="ghost">{copy.retry}</HubButton>}>
            {copy.offline}
          </HubStatus>
        </div>
      </Cell>
      <Cell title={copy.sessionTime}>
        <div style={row}>
          <HubSpinner label={copy.loadingRegion} />
          <HubTimer sinceMs={performance.now() - 65_000} />
        </div>
        <HubProgress value={0.42} label={copy.sessionTime} />
        <HubProgress label={copy.loadingRegion} />
        <HubMeter value={0.7} label={copy.threshold} />
      </Cell>
      <Cell title={copy.emptyTitle} wide>
        <HubCallout tone="warning" icon={<AlertIcon aria-hidden="true" size={16} />} title={copy.degraded}>
          {copy.emptyDetail}
        </HubCallout>
      </Cell>
      <Cell title={copy.onboardingSteps}>
        <HubStepper steps={steps} />
      </Cell>
    </Section>
  );
}

/** The gallery's stand-in for `scopedVoiceBindingFromEvent`: a combination's display keys, or `null` to keep listening. */
function bindingFromEvent(event: KeyboardEvent): readonly string[] | null {
  const keys: string[] = [];
  if (event.ctrlKey) keys.push("Ctrl");
  if (event.altKey) keys.push("Alt");
  if (event.shiftKey) keys.push("Shift");
  if (event.metaKey) keys.push("Win");
  if (event.key === "Enter" || event.key === " ") return null;
  keys.push(event.key.length === 1 ? event.key.toUpperCase() : event.key);
  return keys;
}

function UtilitySection({ copy, messages }: { copy: Copy; messages: Messages }) {
  const [advancedOpen, setAdvancedOpen] = useState(false);
  const [shortcut, setShortcut] = useState<readonly string[] | null>(["Ctrl", "Shift", "T"]);
  return (
    <Section title={copy.utility}>
      <Cell title={copy.inviteLink}>
        <HubCopyField
          value="hub://join/tokyo-trip"
          label={copy.inviteLink}
          copyLabel={messages.ui.copyField.copy}
          copiedLabel={messages.ui.copyField.copied}
          failedLabel={messages.ui.copyField.failed}
        />
        <HubCopyField
          value="7f3a91c208e4b5d6"
          label={copy.deviceId}
          copyLabel={messages.ui.copyField.copy}
          copiedLabel={messages.ui.copyField.copied}
          format="middle"
        />
      </Cell>
      <Cell title={copy.qrLabel}>
        <HubQrFrame value="hub://join/tokyo-trip" label={copy.qrLabel} size={96} />
      </Cell>
      <Cell title={copy.attach}>
        <HubFileTrigger label={copy.attach} icon={<Paperclip aria-hidden="true" size={16} />} onFiles={() => undefined} />
      </Cell>
      <Cell title={copy.messageToolbar}>
        <HubToolbar
          label={copy.messageToolbar}
          items={[
            { id: "reply", content: <HubIconButton label={copy.reply}><Search aria-hidden="true" size={14} /></HubIconButton> },
            { id: "edit", content: <HubIconButton label={copy.edit}><Plus aria-hidden="true" size={14} /></HubIconButton> },
            { id: "more", content: <HubIconButton label={copy.more}><Minus aria-hidden="true" size={14} /></HubIconButton> },
          ]}
        />
      </Cell>
      <Cell title={copy.pushToTalk}>
        <HubField label={copy.pttKey}>
          <HubShortcutRecorder
            value={shortcut}
            onCapture={(event) => {
              const binding = bindingFromEvent(event);
              if (binding === null) return false;
              setShortcut(binding);
              return true;
            }}
            onClear={() => setShortcut(null)}
            recordLabel={messages.ui.shortcutRecorder.record}
            listeningLabel={messages.ui.shortcutRecorder.listening}
            clearLabel={messages.ui.shortcutRecorder.clear}
          />
        </HubField>
      </Cell>
      <Cell title={copy.advanced} wide>
        <HubDisclosure open={advancedOpen} onOpenChange={setAdvancedOpen} trigger={copy.advanced}>
          <p data-type="body">{copy.advancedBody}</p>
        </HubDisclosure>
        <HubAccordion
          value={["a"]}
          onValueChange={() => undefined}
          items={[
            { id: "a", trigger: copy.accordionA, content: <p data-type="body">{copy.accordionADetail}</p> },
            { id: "b", trigger: copy.accordionB, content: <p data-type="body">{copy.accordionBDetail}</p> },
          ]}
        />
      </Cell>
    </Section>
  );
}
