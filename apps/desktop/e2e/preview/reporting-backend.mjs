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
          targetKind: 1,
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
              truncated: false,
              check: "matches",
            },
          ],
          state: 0,
        },
        {
          reportId: hexId("preview-report-2"),
          reporter: author,
          canOpenMessage: false,
          createdAtMs: Date.now() - 3600000,
          targetKind: 2,
          targetAccount: author,
          channelId: null,
          messageId: null,
          reason: 1,
          note: "Repeated promotional links.",
          evidence: [],
          state: 2,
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
    report_delivery_status() {
      return { received: false, hasRecipients: true };
    },
    compose_report_email() {
      throw { code: "report_mail_client_unavailable" };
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
        rows: args.cursor ? [] : book(space),
        nextCursor: null,
      };
    },
    submit_private_report({ input }) {
      const space = context.memberSpace(input.spaceId);
      const reportId = hexId(`report:${input.nonce}`);
      if (!book(space).some((r) => r.reportId === reportId))
        book(space).push({
          reportId,
          reporter: context.localAccountId(),
          canOpenMessage: true,
          createdAtMs: input.createdAtMs,
          targetKind: input.targetKind,
          targetAccount: input.targetAccount,
          channelId: input.channelId,
          messageId: input.messageId,
          reason: input.reason,
          note: input.note,
          evidence: input.evidence.map((e) => ({ ...e, check: "notCheckable" })),
          state: 0,
        });
      return { reportId, received: false, hasRecipients: true };
    },
    resolve_private_report(args) {
      const space = context.memberSpace(args.spaceId);
      permitted(space);
      const row = book(space).find((r) => r.reportId === args.reportId);
      if (!row) refuse("scoped_not_found");
      row.state = Math.max(row.state, args.terminal);
    },
  };
}
