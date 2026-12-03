// Who a "@name" in a message can be, and who the reader is (test round 1, T22). A timeline knows
// its people (the members of a Space; the two people of a conversation) and hands them to its
// rows through this context, so a row need not be given them one by one and the directory that
// finds the mentions is built once for all of a timeline's rows. Outside a timeline (a gallery) the
// context is empty: no "@name" is a pill and no message is a mention.

import { createContext, useContext, useMemo, type ReactNode } from "react";

import {
  buildMentionDirectory,
  EMPTY_MENTION_DIRECTORY,
  type MentionDirectory,
} from "../../shared/ui/composite/messageMarkup/mentionMatch";


export interface MentionEnvironment {
  /** Finds the mentions in a text. */
  directory: MentionDirectory;
  /** The names the reader is mentioned by: the profile name and the Space's own. */
  selfNames: readonly string[];
  /** A member's current name by account id, so a #220 member mention follows a rename. */
  memberName?(accountId: string): string | undefined;
  /** Opens a member's profile, as pressing the member anywhere else does. */
  openMember?(accountId: string, anchor?: HTMLElement | null): void;
  /** A role's current name by role id. */
  roleName?(roleId: string): string | undefined;
}

const NO_NAMES: readonly string[] = [];

const EMPTY_ENVIRONMENT: MentionEnvironment = {
  directory: EMPTY_MENTION_DIRECTORY,
  selfNames: NO_NAMES,
};

const MentionEnvironmentContext = createContext<MentionEnvironment>(EMPTY_ENVIRONMENT);

export interface ChannelMentionEnvironment {
  /** Opens a channel a #220 reference names. */
  open(channelId: string): void;
  /** The channel's current name, when this reader can see it. */
  name?(channelId: string): string | undefined;
}

const NO_OPEN_CHANNEL = () => undefined;

const EMPTY_CHANNEL_ENVIRONMENT: ChannelMentionEnvironment = {
  open: NO_OPEN_CHANNEL,
};

const ChannelMentionEnvironmentContext =
  createContext<ChannelMentionEnvironment>(EMPTY_CHANNEL_ENVIRONMENT);

/** Opens a message's channel references in this timeline. */
export function ChannelMentionProvider({
  onOpen,
  name,
  children,
}: {
  onOpen?(channelId: string): void;
  name?(channelId: string): string | undefined;
  children: ReactNode;
}) {
  const value = useMemo<ChannelMentionEnvironment>(
    () => ({ open: onOpen ?? NO_OPEN_CHANNEL, ...(name === undefined ? {} : { name }) }),
    [name, onOpen],
  );
  return (
    <ChannelMentionEnvironmentContext.Provider value={value}>
      {children}
    </ChannelMentionEnvironmentContext.Provider>
  );
}

export function MentionEnvironmentProvider({
  names,
  selfNames,
  memberName,
  onOpenMember,
  roleName,
  children,
}: {
  /** Everyone a "@name" can name. */
  names: readonly string[];
  selfNames: readonly string[];
  memberName?(accountId: string): string | undefined;
  onOpenMember?(accountId: string, anchor?: HTMLElement | null): void;
  roleName?(roleId: string): string | undefined;
  children: ReactNode;
}) {
  const value = useMemo<MentionEnvironment>(
    () => ({
      directory: buildMentionDirectory(names, selfNames),
      selfNames,
      ...(memberName === undefined ? {} : { memberName }),
      ...(onOpenMember === undefined ? {} : { openMember: onOpenMember }),
      ...(roleName === undefined ? {} : { roleName }),
    }),
    [memberName, names, onOpenMember, roleName, selfNames],
  );
  return (
    <MentionEnvironmentContext.Provider value={value}>
      {children}
    </MentionEnvironmentContext.Provider>
  );
}

export function useMentionEnvironment(): MentionEnvironment {
  return useContext(MentionEnvironmentContext);
}

export function useChannelMentionEnvironment(): ChannelMentionEnvironment {
  return useContext(ChannelMentionEnvironmentContext);
}
