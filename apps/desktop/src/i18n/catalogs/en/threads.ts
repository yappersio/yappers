/**
 * Threads and forum channels (docs/design/threads.md): the summary under a message that has a
 * thread, the thread panel, the Threads list, the sidebar's thread rows, the forum's post list,
 * the New post dialog and the forum's tag settings.
 */
type AgoUnit = "m" | "h" | "d";

export const threadsMessages = {
  // A message that starts or has a thread.
  createThread: "Create thread",
  openThread: "Open thread",
  threadReplies: (count: number): string => (count === 1 ? "1 reply" : `${count} replies`),
  threadNoReplies: "No replies yet",
  threadLastReply: (count: number, ago: string): string =>
    `${count === 1 ? "1 reply" : `${count} replies`} · last reply ${ago}`,
  threadSummaryLabel: (title: string): string => `Open thread: ${title}`,
  threadStarted: "started a thread",
  threadSeparator: " · ",
  threadSeeAll: "See all threads",
  threadAgoNow: "just now",
  threadAgo: (count: number, unit: AgoUnit): string => `${count}${unit}`,
  threadMediaPreview: "Sent an attachment",

  // The Threads list.
  threadsTitle: "Threads",
  threadsOpen: "Threads",
  threadsTabsLabel: "Thread state",
  threadsTabActive: "Active",
  threadsTabArchived: "Archived",
  threadsEmptyActive: "No active threads. Start one to talk something through.",
  threadsEmptyArchived: "Nothing archived yet.",
  threadsLoading: "Loading threads…",
  threadsErrorTitle: "Threads didn't load",
  threadsRetry: "Try again",
  threadsListLabel: (channelName: string): string => `Threads in ${channelName}`,
  newThread: "New thread",
  threadUnread: (count: number): string => (count === 1 ? "1 unread message" : `${count} unread messages`),
  threadBadgeLocked: "Locked",
  threadBadgeHidden: "Hidden",
  threadBadgeFollowing: "Following",
  threadUnhideAction: "Unhide",

  // The sidebar's nested rows.
  sidebarThreadLabel: (title: string): string => `Thread: ${title}`,
  sidebarMoreThreads: (count: number): string =>
    count === 1 ? "1 more thread" : `${count} more threads`,

  // The thread panel.
  threadPanelTitle: "Thread",
  threadClose: "Close thread",
  threadOpenFull: "Open full size",
  threadBackToChannel: "Back to channel",
  threadActions: "Thread actions",
  threadJoin: "Join",
  threadLeave: "Leave",
  threadRename: "Rename thread",
  threadArchive: "Archive thread",
  threadUnarchive: "Unarchive",
  threadLock: "Lock thread",
  threadUnlock: "Unlock thread",
  threadHide: "Hide thread",
  threadUnhide: "Unhide thread",
  threadHideForMe: "Hide for me",
  threadAutoArchive: "Auto-archive",
  threadAutoArchiveOption: (value: "1h" | "24h" | "3d" | "1w"): string => {
    switch (value) {
      case "1h":
        return "After 1 hour";
      case "24h":
        return "After 24 hours";
      case "3d":
        return "After 3 days";
      case "1w":
        return "After 1 week";
    }
  },
  threadsHeaderUnread: "Unread messages in threads you follow",
  threadStartedFrom: "Started from this message",
  threadPostLabel: "Original post",
  threadEmpty: "No replies yet. Say something.",
  threadLoading: "Loading thread…",
  threadErrorTitle: "The thread didn't load",
  threadGone: "This thread isn't available anymore.",
  threadArchivedNotice: "This thread is archived.",
  threadLockedNotice: "This thread is locked.",
  threadNoReplyAccess: "You can't reply in this thread.",
  threadComposerPlaceholder: (title: string): string => `Reply in ${title}`,
  threadTimelineLabel: (title: string): string => `Messages in ${title}`,

  // The name dialog (create and rename).
  threadCreateTitle: "Create thread",
  threadRenameTitle: "Rename thread",
  threadNameLabel: "Thread name",
  threadCreateSubmit: "Create",
  threadRenameSubmit: "Save",
  threadNameRequired: "Give the thread a name.",
  threadFirstMessageLabel: "First message",

  // Hide for everyone (a moderator) and for me.
  threadHideConfirmTitle: "Hide this thread for everyone?",
  threadHideConfirmDetail: "Members stop seeing it. Moderators can unhide it later.",
  threadHideConfirm: "Hide thread",
  threadHiddenForMe: "Thread hidden for you",
  threadUndo: "Undo",
  threadActionFailed: "That didn't work",

  // The forum's post list.
  forumPostsLabel: (channelName: string): string => `Posts in ${channelName}`,
  forumNewPost: "New post",
  forumSortLabel: "Sort posts",
  forumSortActivity: "Recent activity",
  forumSortCreated: "Newest first",
  forumTagFilterLabel: "Filter by tag",
  forumAllTags: "All",
  forumEmpty: "No posts yet. Start the first one.",
  forumNoMatch: "No posts with this tag.",
  forumLoading: "Loading posts…",
  forumErrorTitle: "Posts didn't load",
  forumPostBy: (author: string): string => `by ${author}`,
  forumPostLabel: (title: string): string => `Open post: ${title}`,
  forumLastActivity: (ago: string): string => `active ${ago}`,
  forumUnknownTag: "Tag",

  // New post.
  forumPostDialogTitle: "New post",
  forumPostTitleLabel: "Title",
  forumPostBodyLabel: "Post",
  forumPostTagsLabel: "Tags",
  forumPostTagsHint: (max: number): string => `Pick up to ${max}.`,
  forumPostTagRequired: "Pick at least one tag.",
  forumPostTitleRequired: "Give the post a title.",
  forumPostBodyRequired: "Write something first.",
  forumPostSubmit: "Post",

  // The forum's tag settings.
  forumTagsTab: "Tags",
  forumTagsHeading: "Post tags",
  forumTagsHint: "Tags help people find posts. Up to 20.",
  forumTagsLoading: "Loading tags…",
  forumTagsErrorTitle: "Tags didn't load",
  forumTagNameLabel: "Tag name",
  forumTagEmojiLabel: "Emoji",
  forumTagAdd: "Add tag",
  forumTagRemove: (name: string): string => `Remove tag ${name}`,
  forumTagsRequire: "Every post needs a tag",
  forumTagsSave: "Save tags",
  forumTagsSaved: "Tags saved",
  forumTagsEmpty: "No tags yet.",
} as const;
