// In-memory reporting fixtures only; never transport or account-authority data.
import { hexId } from "./ids.mjs";
import { permissionsOf } from "./scoped-state.mjs";
import { refuse } from "./scoped-context.mjs";
export function reportingHandlers(context) {
  const books = new Map();
  function book(space) {
    if (!books.has(space.spaceId)) {
      const channel =
        space.channels.find((c) => c.channelType === "text" || c.type === "text") ??
        space.channels[0];
      const author =
        space.members.find((m) => m.accountId !== context.localAccountId())?.accountId ??
        hexId("report-author");
      const messageId = hexId("reported-message");
      books.set(space.spaceId, [
        {
          reportId: hexId("preview-report-1"),
          reporter: author,
          canOpenMessage: true,
          createdAtMs: Date.now() - 120000,
          targetAccount: author,
          channelId: channel.channelId,
          messageId,
          reason: 2,
          note: "Repeated insults after I asked them to stop.",
          evidence: [
            {
              channelId: channel.channelId,
              messageId,
              authorId: author,
              createdAtMs: Date.now() - 150000,
              text: "You do not belong here. Leave this group.",
              check: "matches",
            },
          ],
          state: "open",
        },
        {
          reportId: hexId("preview-report-2"),
          reporter: author,
          canOpenMessage: false,
          createdAtMs: Date.now() - 3600000,
          targetAccount: author,
          channelId: null,
          messageId: null,
          reason: 1,
          note: "Repeated promotional links.",
          evidence: [],
          state: "resolved",
        },
      ]);
    }
    return books.get(space.spaceId);
  }
  function permitted(space) {
    if (
      !["delete_others_messages", "kick", "ban"].some((p) =>
        permissionsOf(space, context.localAccountId()).includes(p),
      )
    )
      refuse("scoped_rejected");
  }
  return {
    report_delivery_status(args) {
      return { reportId: args.reportId, received: false, hasRecipients: true };
    },
    private_report_facts(args) {
      const space = context.memberSpace(args.spaceId);
      permitted(space);
      return {
        accountId: context.localAccountId(),
        spaceId: space.spaceId,
        rows: args.cursor
          ? []
          : book(space)
              .filter((r) => r.reporter !== context.localAccountId())
              .map(({ reportId, createdAtMs, state }) => ({ reportId, createdAtMs, state })),
        nextCursor: null,
      };
    },
    private_reports(args) {
      const space = context.memberSpace(args.spaceId);
      permitted(space);
      return {
        accountId: context.localAccountId(),
        spaceId: space.spaceId,
        rows: args.cursor
          ? []
          : book(space).filter((r) => r.targetAccount !== context.localAccountId()),
        nextCursor: null,
      };
    },
    submit_private_report({ input }) {
      const space = context.memberSpace(input.spaceId);
      // Admins and moderators (anyone holding report moderation) cannot be reported.
      if (
        typeof input.targetAccount === "string" &&
        permissionsOf(space, input.targetAccount).some((permission) =>
          ["delete_others_messages", "kick", "ban"].includes(permission),
        )
      ) {
        refuse("scoped_report_target_staff");
      }
      const reportId = hexId(`report:${input.nonce}`);
      if (!book(space).some((r) => r.reportId === reportId))
        book(space).push({
          reportId,
          reporter: context.localAccountId(),
          canOpenMessage: input.targetKind === 1,
          createdAtMs: input.createdAtMs,
          targetAccount: input.targetAccount,
          channelId: input.channelId,
          messageId: input.messageId,
          reason: input.reason,
          note: input.note,
          evidence: input.evidence.map((e) => ({ ...e, check: "notCheckable" })),
          state: "open",
        });
      return { reportId, received: false, hasRecipients: true };
    },
    resolve_private_report(args) {
      const space = context.memberSpace(args.spaceId);
      permitted(space);
      const row = book(space).find((r) => r.reportId === args.reportId);
      if (!row) refuse("scoped_rejected");
      // Resolved wins over dismissed, as signed decisions merge.
      if (row.state !== "resolved") row.state = args.terminal;
    },
  };
}
