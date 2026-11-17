// Pixel City's decor kit (design-system 2.7, 4.5), loaded lazily by the
// manifest. Slots Pixel City does not override keep their defaults: the
// world backdrop (the skyline bar is the world; nothing sits behind the
// panels), the channel list decoration and the context card (none).

import type { DecorKit } from "../../../theme/decorSlots";
import { ArrivalEffect } from "./ArrivalEffect";
import { ChannelStart } from "./ChannelStart";
import { DeliveryTickArt } from "./DeliveryTickArt";
import { EmptyArt } from "./EmptyArt";
import { Frame } from "./Frame";
import { HomeHero } from "./HomeHero";
import { LinkMap } from "./LinkMap";
import { LoaderArt } from "./LoaderArt";
import { OnboardingStage } from "./OnboardingStage";
import { ShellLayout } from "./ShellLayout";
import { SpaceBuildingsProvider } from "./SpaceBuildingsProvider";
import { SpaceHeader } from "./SpaceHeader";
import { SpacePeek } from "./SpacePeek";
import { SpaceSwitcher } from "./SpaceSwitcher";
import { SpeakingRing } from "./SpeakingRing";
import { Texture } from "./Texture";
import { TrafficArt } from "./TrafficArt";
import { VoiceStageDecor } from "./VoiceStageDecor";
import { Wordmark } from "./Wordmark";

export const pixelDecor: DecorKit = {
  ShellLayout,
  SpaceBuildingsProvider,
  SpaceSwitcher,
  SpacePeek,
  SpaceHeader,
  LinkMap,
  VoiceStageDecor,
  SpeakingRing,
  Frame,
  Texture,
  ArrivalEffect,
  DeliveryTickArt,
  ChannelStart,
  Wordmark,
  EmptyArt,
  OnboardingStage,
  HomeHero,
  TrafficArt,
  LoaderArt,
};
