// The Night Transit decor kit (design-system 2.7): every slot the pack draws.
// Frame and Texture keep the defaults (4.2.1).

import type { DecorKit } from "../../../theme/decorSlots";
import { ArrivalEffect } from "./ArrivalEffect";
import { ChannelListDecor } from "./ChannelListDecor";
import { ChannelStart } from "./ChannelStart";
import { ContextCard } from "./ContextCard";
import { DeliveryTickArt } from "./DeliveryTickArt";
import { EmptyArt } from "./EmptyArt";
import { Frame } from "./Frame";
import { HomeHero } from "./HomeHero";
import { LinkMap } from "./LinkMap";
import { LoaderArt } from "./LoaderArt";
import { OnboardingStage } from "./OnboardingStage";
import { ShellLayout } from "./ShellLayout";
import { SpaceHeader } from "./SpaceHeader";
import { SpacePeek } from "./SpacePeek";
import { SpaceSwitcher } from "./SpaceSwitcher";
import { SpeakingRing } from "./SpeakingRing";
import { Texture } from "./Texture";
import { TrafficArt } from "./TrafficArt";
import { VoiceStageDecor } from "./VoiceStageDecor";
import { Wordmark } from "./Wordmark";
import { WorldBackdrop } from "./WorldBackdrop";

export const nightDecor: DecorKit = {
  ShellLayout,
  WorldBackdrop,
  SpaceSwitcher,
  SpacePeek,
  SpaceHeader,
  ChannelListDecor,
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
  ContextCard,
  TrafficArt,
  LoaderArt,
};
