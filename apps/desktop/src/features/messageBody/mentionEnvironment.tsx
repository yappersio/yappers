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
}

const NO_NAMES: readonly string[] = [];

const EMPTY_ENVIRONMENT: MentionEnvironment = {
  directory: EMPTY_MENTION_DIRECTORY,
  selfNames: NO_NAMES,
};

const MentionEnvironmentContext = createContext<MentionEnvironment>(EMPTY_ENVIRONMENT);

export function MentionEnvironmentProvider({
  names,
  selfNames,
  children,
}: {
  /** Everyone a "@name" can name. */
  names: readonly string[];
  selfNames: readonly string[];
  children: ReactNode;
}) {
  const value = useMemo<MentionEnvironment>(
    () => ({ directory: buildMentionDirectory(names, selfNames), selfNames }),
    [names, selfNames],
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
