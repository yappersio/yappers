// A Space's onboarding for the scoped preview backend: the three commands of
// `src/bridge/scopedOnboardingBridge.ts` (`scoped_space_onboarding`, `scoped_set_space_onboarding`,
// `scoped_accept_space_onboarding`) over one onboarding per Space that the commands really change.
//
// A save that changes the content or asks everyone again raises the required version; the local
// member is asked again only when the save says so (existing members are not asked by an edit), and
// the owner and every Admin never are. An acceptance of any other version, or of a turned-off
// onboarding, is `scoped_rejected`; a bad answer list (wrong count, repeated or out-of-range index, several for a single choice, none for a required question) is `scoped_invalid_input`.
//
// `preview_set_onboarding_pending` is preview only (the console, a scenario's steps): it makes
// this device's member owe the Space's current onboarding, as a fresh join does.

import { refuse, scope } from "./scoped-context.mjs";
import { permissionsOf } from "./scoped-state.mjs";

const OFFERABLE = [
  "view_channel",
  "send_message",
  "join_voice",
  "speak",
  "add_reactions",
  "attach_files",
  "stream",
  "use_soundboard",
  "create_threads",
  "send_in_threads",
];
const UTF8 = new TextEncoder();

function bytes(text) {
  return UTF8.encode(text).length;
}

export function onboardingHandlers(context) {
  /** Per Space: the onboarding, and the version the local member accepted. */
  const held = new Map();

  function entry(spaceId) {
    let current = held.get(spaceId);
    if (current === undefined) {
      current = { onboarding: null, accepted: null };
      held.set(spaceId, current);
    }
    return current;
  }

  function privileged(space) {
    return permissionsOf(space, context.localAccountId()).includes("manage_space");
  }

  function status(space) {
    const current = entry(space.spaceId);
    const onboarding = current.onboarding;
    return {
      onboarding: onboarding === null ? null : structuredClone(onboarding),
      pending:
        onboarding !== null &&
        onboarding.enabled &&
        !privileged(space) &&
        (current.accepted ?? 0) < onboarding.requiredVersion,
      acceptedVersion: current.accepted,
      canManage: privileged(space),
    };
  }

  function valid(space, draft) {
    const roles = new Set();
    const questions = draft.questions ?? [];
    if (bytes(draft.welcome ?? "") > 1_000) return false;
    const rules = (draft.rules ?? []).map((rule) => rule.trim()).filter((rule) => rule.length > 0);
    if (rules.length > 10 || rules.some((rule) => bytes(rule) > 300)) return false;
    if (questions.length > 4) return false;
    for (const question of questions) {
      const title = question.title.trim();
      if (title.length === 0 || bytes(title) > 120 || /[\r\n]/u.test(title)) return false;
      if (question.options.length < 1 || question.options.length > 8) return false;
      for (const option of question.options) {
        const label = option.label.trim();
        if (label.length === 0 || bytes(label) > 60 || /[\r\n]/u.test(label)) return false;
        for (const roleId of option.roleIds) {
          const role = space.roles.find((candidate) => candidate.roleId === roleId);
          if (role === undefined || !role.permissions.every((permission) => OFFERABLE.includes(permission))) {
            return false;
          }
          roles.add(roleId);
        }
      }
    }
    return roles.size <= 16;
  }

  return {
    scoped_space_onboarding(args) {
      return status(context.memberSpace(args.spaceId));
    },
    scoped_set_space_onboarding(args) {
      const space = context.memberSpace(args.spaceId);
      context.requirePermission(space, "manage_space");
      const draft = args.draft;
      if (!valid(space, draft)) refuse("scoped_invalid_input");
      const current = entry(space.spaceId);
      const next = {
        operationId: context.nextId("onboarding"),
        enabled: draft.enabled,
        requiredVersion: (current.onboarding?.requiredVersion ?? 0) + 1,
        appliesFromMs: Date.now(),
        welcome: draft.welcome.trim(),
        rules: draft.rules.map((rule) => rule.trim()).filter((rule) => rule.length > 0),
        questions: draft.questions.map((question) => ({
          title: question.title.trim(),
          multiple: question.multiple,
          required: question.required,
          options: question.options.map((option) => ({
            label: option.label.trim(),
            roleIds: [...new Set(option.roleIds)].sort(),
          })),
        })),
      };
      const unchanged =
        current.onboarding !== null &&
        JSON.stringify({ ...current.onboarding, operationId: 0, requiredVersion: 0, appliesFromMs: 0 }) ===
          JSON.stringify({ ...next, operationId: 0, requiredVersion: 0, appliesFromMs: 0 });
      if (unchanged && !draft.askEveryoneAgain) return { operationId: current.onboarding.operationId };
      // Members already in the Space are not asked, unless the save asks everyone again.
      current.accepted = draft.askEveryoneAgain ? null : next.requiredVersion;
      current.onboarding = next;
      context.invalidate(scope.space(space.spaceId));
      return { operationId: next.operationId };
    },
    scoped_accept_space_onboarding(args) {
      const space = context.memberSpace(args.spaceId);
      const current = entry(space.spaceId);
      const onboarding = current.onboarding;
      if (onboarding === null || !onboarding.enabled || onboarding.requiredVersion !== args.acceptedVersion) {
        refuse("scoped_rejected");
      }
      const answers = args.answers;
      if (!Array.isArray(answers) || answers.length !== onboarding.questions.length) refuse("scoped_invalid_input");
      const roles = new Set();
      onboarding.questions.forEach((question, q) => {
        const chosen = answers[q];
        if (!Array.isArray(chosen) || new Set(chosen).size !== chosen.length) refuse("scoped_invalid_input");
        if (chosen.some((index) => !Number.isInteger(index) || index < 0 || index >= question.options.length)) {
          refuse("scoped_invalid_input");
        }
        if ((!question.multiple && chosen.length > 1) || (question.required && chosen.length === 0)) {
          refuse("scoped_invalid_input");
        }
        for (const index of chosen) for (const roleId of question.options[index].roleIds) roles.add(roleId);
      });
      const member = space.members.find((candidate) => candidate.accountId === context.localAccountId());
      if (member !== undefined) {
        for (const roleId of roles) {
          if (!member.roleIds.includes(roleId)) member.roleIds.push(roleId);
        }
      }
      current.accepted = onboarding.requiredVersion;
      context.invalidate(scope.space(space.spaceId));
      return { operationId: context.nextId("onboarding-accept") };
    },
    preview_set_onboarding_pending(args) {
      const space = context.memberSpace(args.spaceId);
      entry(space.spaceId).accepted = args.pending ? null : (entry(space.spaceId).onboarding?.requiredVersion ?? null);
      context.invalidate(scope.space(space.spaceId));
      return null;
    },
  };
}
