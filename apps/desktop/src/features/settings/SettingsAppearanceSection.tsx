import { Check, Play, RotateCcw } from "lucide-react";
import { useEffect, useRef, useState, type CSSProperties } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import { ExperiencePicker, type ExperiencePickerHandle } from "../../shared/theme/ExperiencePicker";
import { useAppearance } from "../../shared/theme/useAppearance";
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
import {
  setHomePlace,
  useHomePlace,
  type PlaceRef,
} from "../../state/appearance/spaceArtStore";
import { SettingsGroup, SettingsPage, SettingsResult, SettingsRow } from "./SettingsPage";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";

export function homePlaceKey(place:PlaceRef):string {return place.kind==="catalog"?place.id:`scene-${place.variant}`;}
export function homePlaceFromKey(key:string,accountId:string):PlaceRef|null {
  if(isCatalogImageId(key))return {kind:"catalog",id:key};
  const match=/^scene-([0-3])$/.exec(key);return match===null?null:{kind:"generated",seed:accountId,variant:Number(match[1]) as 0|1|2|3};
}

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
  const previewActive = useAppearanceStore((state) => state.preview !== null);
  const saveFailed = useAppearanceStore((state) => state.saveFailed);
  const homePlace = useHomePlace();
  const {effective:{look}}=useAppearance();
  const [homeIntent,setHomeIntent]=useState<{accountId:string;look:string;key:string}|null>(null);
  const homeIntentRef=useRef<{accountId:string;look:string;key:string}|null>(null);
  const scope=`${accountId}:${look}`;const homeScope=useRef(scope);homeScope.current=scope;
  const displayedHome=homeIntent?.accountId===accountId&&homeIntent.look===look?homeIntent.key:homePlaceKey(homePlace);
  function persistHomeIntent(){const intent=homeIntentRef.current;if(homeScope.current!==scope||intent?.accountId!==accountId||intent.look!==look)return;const place=homePlaceFromKey(intent.key,accountId);if(place!==null)setHomePlace(place);}
  useEffect(()=>{homeIntentRef.current=null;setHomeIntent(null);},[accountId,look]);

  // Leaving the section with an uncommitted preview rolls back instantly
  // (design-system 10.12.3.1 rule 5); the picker does the same for the look.
  useEffect(() => () => appearanceStore.getState().rollbackPreview(), []);

  async function keepChanges() {
    try {
      await pickerRef.current?.commit();
    } catch {
      return;
    }
    persistHomeIntent();
    appearanceStore.getState().commitPreview();
  }

  async function resetAppearance() {
    const result = await confirm({
      title: text.resetAppearanceConfirmTitle,
      description: text.resetAppearanceConfirmBody,
      confirmLabel: text.resetAppearanceConfirmAction,
      tone: "danger",
    });
    if (result.status === "confirmed") appearanceStore.getState().reset();
  }

  return (
    <SettingsPage
      titleId={titleId}
      scope={text.scopeDevice}
      title={text.appearanceTitle}
      description={text.appearanceDescription}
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

      {/* The picker spans the group: its legend names it, the group's description says what it is. */}
      <SettingsGroup description={text.homePlaceDescription}>
        <BackdropPicker key={`${accountId}:${look}`} seed={accountId} look={look} legend={text.homePlace} value={displayedHome}
          onValueIntent={(key)=>{if(homeScope.current!==scope)return;const intent={accountId,look,key};homeIntentRef.current=intent;setHomeIntent(intent);}}
          onValueChange={(key)=>{if(homeScope.current===scope&&homeIntentRef.current?.accountId===accountId&&homeIntentRef.current.look===look&&homeIntentRef.current.key===key)persistHomeIntent();}}/>
      </SettingsGroup>

      <SettingsGroup title={text.renderingTitle}>
        <SettingsRow
          label={text.material}
          description={
            document.autoTuned.material
              ? `${text.materialDescription} · ${text.autoTunedNote}`
              : text.materialDescription
          }
        >
          <HubSegmented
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
        <SettingsRow label={text.motion} description={isMobileRuntime() ? messages.appearance.motionDeviceDescription : undefined}>
          <HubSegmented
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
        <SettingsRow label={text.portalPreviewLabel}>
          <PortalPlayPreview portals={document.portals} label={text.playPreview} />
        </SettingsRow>
        <SettingsRow
          label={text.ambientEffects}
          description={
            document.autoTuned.ambient
              ? `${text.ambientDescription} · ${text.autoTunedNote}`
              : text.ambientDescription
          }
        >
          <HubSegmented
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
        <SettingsRow label={text.density} description={text.densityDescription}>
          <HubSegmented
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
            <HubButton type="button" variant="quiet" onClick={() => appearanceStore.getState().rollbackPreview()}>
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
