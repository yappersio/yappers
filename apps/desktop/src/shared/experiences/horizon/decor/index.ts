// Horizon's decor kit (design-system 2.7, 4.4): the pack's component for
// each decor slot, loaded lazily with the pack's other kits. `PreviewArt` is
// the manifest's eager miniature; the channel list keeps the default (the
// mockup draws nothing behind its rows).

import type { DecorKit } from "../../../theme/decorSlots";
import { ArrivalEffect } from "./ArrivalEffect";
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

export const horizonDecorKit: DecorKit = {
  ShellLayout,
  WorldBackdrop,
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
  ContextCard,
  TrafficArt,
  LoaderArt,
};
