import { Check, Play, RotateCcw } from "lucide-react";
import { Suspense, useEffect, useRef, useState, useSyncExternalStore, type CSSProperties } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import { ExperiencePicker, type ExperiencePickerHandle } from "../../shared/theme/ExperiencePicker";
import { useAppearance } from "../../shared/theme/useAppearance";
import {
  appearancePreviewsPending,
  appearanceSettingsFor,
  appearanceSettingsPlacementFor,
  commitAppearancePreviews,
  resetAppearancePreviews,
  rollbackAppearancePreviews,
  subscribeAppearancePreviews,
} from "../../shared/theme/packRegistry";
import { BackdropPicker } from "../../shared/ui/art/BackdropPicker";
import { isCatalogImageId } from "../../shared/ui/art/catalogModel";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubSegmented } from "../../shared/ui/primitive/HubSegmented";
import {
  appearanceStore,
  currentDocument,
  useAppearanceStore,
} from "../../state/appearance/appearanceStore";
import type {
  AppearanceAmbient,
  AppearanceDensity,
  AppearanceMaterial,
  AppearanceMotion,
  AppearancePortals,
} from "../../state/appearance/appearanceSchema";
import { setHomePlace, useHomePlace } from "../../state/appearance/spaceArtStore";
import { SettingsGroup, SettingsPage, SettingsResult, SettingsRow } from "./SettingsPage";


/**
 * The Play preview of design-system 10.12.3: a contained crossfade between
 * two sample places, timed by the `portals` preference. `PortalHost` is a
 * full-viewport singleton meant for real navigation (design-system 5.3), not
 * a bounded settings row, so this is an honest, self-contained stand-in
 * (transform and opacity only) rather than the real portal engine.
 */
function PortalPlayPreview({ portals, label }: { portals: AppearancePortals; label: string }) {
  const [shown, setShown] = useState<"a" | "b">("a");
  const { reduced } = useAppearance();
  const durationMs = portals === "full" ? 480 : 200;
  return (
    <div data-scope="settings-page" data-part="portal-preview"
      className="hub-has-scope hub-scope-settings-page hub-has-part hub-part-portal-preview"
    >
      <div
        data-scope="settings-page"
        data-part="portal-preview-stage"
        data-phase={shown}
        data-scale={portals === "full" ? "" : undefined}
        style={{ "--hub-portal-preview-ms": reduced.motion ? "0ms" : `${durationMs}ms` } as CSSProperties}
        aria-hidden="true"
        className="hub-has-scope hub-scope-settings-page hub-has-part hub-part-portal-preview-stage"
      >
        <span data-scope="settings-page" data-part="portal-preview-card" data-slot="a"
          className={
            "hub-has-scope " +
            "hub-scope-settings-page " +
            "hub-has-part " +
            "hub-part-portal-preview-card"
          }
        />
        <span data-scope="settings-page" data-part="portal-preview-card" data-slot="b"
          className={
            "hub-has-scope " +
            "hub-scope-settings-page " +
            "hub-has-part " +
            "hub-part-portal-preview-card"
          }
        />
      </div>
      <HubButton type="button" size="compact" onClick={() => setShown((phase) => (phase === "a" ? "b" : "a"))}>
        <Play aria-hidden="true" size={14} />
        {label}
      </HubButton>
    </div>
  );
}

export function SettingsAppearanceSection({ accountId }: { accountId: string }) {
  const { messages } = useI18n();
  const text = messages.settings;
  const confirm = useConfirm();
  const pickerRef = useRef<ExperiencePickerHandle>(null);
  const titleId = "settings-appearance-title";
  const document = useAppearanceStore(currentDocument);
  const documentPreview = useAppearanceStore((state) => state.preview !== null);
  // A pack's own Appearance setting previews through the same bar.
  const packPreview = useSyncExternalStore(subscribeAppearancePreviews, appearancePreviewsPending);
  const previewActive = documentPreview || packPreview;
  const saveFailed = useAppearanceStore((state) => state.saveFailed);
  const homePlace = useHomePlace();
  const {effective:{look}}=useAppearance();
  const LookSettings = appearanceSettingsFor(look);
  const lookSettingsPlacement = appearanceSettingsPlacementFor(look);
  const [homeIntent,setHomeIntent]=useState<{accountId:string;look:string;key:string}|null>(null);
  const homeIntentRef=useRef<{accountId:string;look:string;key:string}|null>(null);
  const scope=`${accountId}:${look}`;const homeScope=useRef(scope);homeScope.current=scope;
  const displayedHome=homeIntent?.accountId===accountId&&homeIntent.look===look?homeIntent.key:homePlace.id;
  function persistHomeIntent(){const intent=homeIntentRef.current;if(homeScope.current!==scope||intent?.accountId!==accountId||intent.look!==look)return;if(isCatalogImageId(intent.key))setHomePlace({kind:"catalog",id:intent.key});}
  useEffect(()=>{homeIntentRef.current=null;setHomeIntent(null);},[accountId,look]);

  // Leaving the section with an uncommitted preview rolls back instantly
  // (design-system 10.12.3.1 rule 5); the picker does the same for the look,
  // and pack-owned settings share the same preview bar.
  useEffect(() => () => {
    rollbackAppearancePreviews();
    appearanceStore.getState().rollbackPreview();
  }, []);

  async function keepChanges() {
    try {
      await pickerRef.current?.commit();
    } catch {
      return;
    }
    persistHomeIntent();
    commitAppearancePreviews();
    appearanceStore.getState().commitPreview();
  }

  async function resetAppearance() {
    const result = await confirm({
      title: text.resetAppearanceConfirmTitle,
      description: text.resetAppearanceConfirmBody,
      confirmLabel: text.resetAppearanceConfirmAction,
      tone: "danger",
    });
    if (result.status === "confirmed") {
      appearanceStore.getState().reset();
      resetAppearancePreviews();
    }
  }

  return (
    <SettingsPage
      titleId={titleId}
      title={text.appearanceTitle}
      actions={
        <HubButton type="button" variant="quiet" onClick={() => void resetAppearance()}>
          <RotateCcw aria-hidden="true" size={15} />
          {text.resetAppearance}
        </HubButton>
      }
    >
      <SettingsGroup>
        <ExperiencePicker variant="settings" labelledBy={titleId} ref={pickerRef} />
      </SettingsGroup>

      {LookSettings && lookSettingsPlacement === "group" && (
        <SettingsGroup><Suspense fallback={null}><LookSettings /></Suspense></SettingsGroup>
      )}
      {/* The picker legend names this group. */}
      <SettingsGroup>
        <BackdropPicker key={`${accountId}:${look}`} look={look} legend={text.homePlace} value={displayedHome}
          onValueIntent={(key)=>{if(homeScope.current!==scope)return;const intent={accountId,look,key};homeIntentRef.current=intent;setHomeIntent(intent);}}
          onValueChange={(key)=>{if(homeScope.current===scope&&homeIntentRef.current?.accountId===accountId&&homeIntentRef.current.look===look&&homeIntentRef.current.key===key)persistHomeIntent();}}/>
      </SettingsGroup>

      <SettingsGroup title={text.renderingTitle}>
        <SettingsRow
          label={text.material}
        >
          <HubSegmented
            phone="select"
            label={text.material}
            value={document.material}
            onValueChange={(value) =>
              appearanceStore.getState().previewPatch({ material: value as AppearanceMaterial })
            }
            options={[
              { value: "glass", label: text.materialGlass },
              { value: "tinted", label: text.materialTinted },
              { value: "solid", label: text.materialSolid },
            ]}
          />
        </SettingsRow>
        <SettingsRow label={text.motion}>
          <HubSegmented
            phone="select"
            label={text.motion}
            value={document.motion}
            onValueChange={(value) =>
              appearanceStore.getState().previewPatch({ motion: value as AppearanceMotion })
            }
            options={[
              { value: "system", label: text.motionSystem },
              { value: "full", label: text.motionFull },
              { value: "reduced", label: text.motionReduced },
            ]}
          />
        </SettingsRow>
        <SettingsRow label={text.portals}>
          <HubSegmented
            phone="select"
            label={text.portals}
            value={document.portals}
            onValueChange={(value) =>
              appearanceStore.getState().previewPatch({ portals: value as AppearancePortals })
            }
            options={[
              { value: "full", label: text.portalsFull },
              { value: "quick", label: text.portalsQuick },
              { value: "off", label: text.portalsOff },
            ]}
          />
        </SettingsRow>
        <SettingsRow wide label={text.portalPreviewLabel}>
          <PortalPlayPreview portals={document.portals} label={text.playPreview} />
        </SettingsRow>
        <SettingsRow
          label={text.ambientEffects}
        >
          <HubSegmented
            phone="select"
            label={text.ambientEffects}
            value={document.ambient}
            onValueChange={(value) =>
              appearanceStore.getState().previewPatch({ ambient: value as AppearanceAmbient })
            }
            options={[
              { value: "on", label: text.ambientOn },
              { value: "low", label: text.ambientLow },
              { value: "off", label: text.ambientOff },
            ]}
          />
        </SettingsRow>
        <SettingsRow label={text.density}>
          <HubSegmented
            phone="select"
            label={text.density}
            value={document.density}
            onValueChange={(value) =>
              appearanceStore.getState().previewPatch({ density: value as AppearanceDensity })
            }
            options={[
              { value: "comfortable", label: text.densityComfortable },
              { value: "compact", label: text.densityCompact },
            ]}
          />
        </SettingsRow>
        {LookSettings && lookSettingsPlacement === "rendering" && (
          <Suspense fallback={null}><LookSettings /></Suspense>
        )}
      </SettingsGroup>

      {saveFailed && <SettingsResult tone="error">{text.appearanceSaveError}</SettingsResult>}
      {/* Rendering and night-schedule previews wait for Keep changes; picked look cards persist.
          The bar that keeps previews comes last and rides the bottom of the view while a
          preview is on (THEME2: the actions at the page's end sat below the fold, so a look
          "didn't apply"). */}
      {previewActive && (
        <div data-scope="settings-page" data-part="preview-bar" role="region" aria-label={text.previewBarLabel}
          className="hub-has-scope hub-scope-settings-page hub-has-part hub-part-preview-bar"
        >
          <p data-scope="settings-page" data-part="preview-note" data-type="body"
            className="hub-has-scope hub-scope-settings-page hub-has-part hub-part-preview-note"
          >
            {text.previewNote}
          </p>
          <div data-scope="settings-page" data-part="preview-actions"
            className="hub-has-scope hub-scope-settings-page hub-has-part hub-part-preview-actions"
          >
            <HubButton type="button" variant="quiet" onClick={() => {
              rollbackAppearancePreviews();
              appearanceStore.getState().rollbackPreview();
            }}>
              {text.cancelPreview}
            </HubButton>
            <HubButton type="button" variant="primary" onClick={() => void keepChanges()}>
              <Check aria-hidden="true" size={16} />
              {text.keepChanges}
            </HubButton>
          </div>
        </div>
      )}
    </SettingsPage>
  );
}
