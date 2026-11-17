// Aperture's decor kit (design-system 2.7, 4.3), loaded lazily by the
// manifest. Slots Aperture does not override keep their defaults: the channel
// list decoration, the frame and texture (none) and the context card (none).

import type { DecorKit } from "../../../theme/decorSlots";
import { ArrivalEffect } from "./ArrivalEffect";
import { ChannelStart } from "./ChannelStart";
import { DeliveryTickArt } from "./DeliveryTickArt";
import { EmptyArt } from "./EmptyArt";
import { HomeHero } from "./HomeHero";
import { LinkMap } from "./LinkMap";
import { LoaderArt } from "./LoaderArt";
import { OnboardingStage } from "./OnboardingStage";
import { ShellLayout } from "./ShellLayout";
import { SpaceHeader } from "./SpaceHeader";
import { SpacePeek } from "./SpacePeek";
import { SpaceSwitcher } from "./SpaceSwitcher";
import { SpeakingRing } from "./SpeakingRing";
import { TrafficArt } from "./TrafficArt";
import { VoiceStageDecor } from "./VoiceStageDecor";
import { Wordmark } from "./Wordmark";
import { WorldBackdrop } from "./WorldBackdrop";

export const lensDecor: DecorKit = {
  ShellLayout,
  SpaceSwitcher,
  SpacePeek,
  SpaceHeader,
  LinkMap,
  VoiceStageDecor,
  SpeakingRing,
  ArrivalEffect,
  DeliveryTickArt,
  ChannelStart,
  Wordmark,
  EmptyArt,
  OnboardingStage,
  HomeHero,
  WorldBackdrop,
  TrafficArt,
  LoaderArt,
};
