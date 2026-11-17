// Relay's decor kit (design-system 2.7, 4.6), loaded lazily by the manifest.
// Slots Relay does not override keep their defaults: the world backdrop
// (none behind panels), the channel list decoration (the numbered sections
// are the channel list's own skin), the voice stage floor, the delivery
// tick glyphs and the context card (none).

import type { DecorKit } from "../../../theme/decorSlots";
import { ArrivalEffect } from "./ArrivalEffect";
import { ChannelStart } from "./ChannelStart";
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
import { Wordmark } from "./Wordmark";

export const relayDecor: DecorKit = {
  ShellLayout,
  SpaceSwitcher,
  SpacePeek,
  SpaceHeader,
  LinkMap,
  SpeakingRing,
  Frame,
  Texture,
  ArrivalEffect,
  ChannelStart,
  Wordmark,
  EmptyArt,
  OnboardingStage,
  HomeHero,
  TrafficArt,
  LoaderArt,
};
