// Settings > Help: "if X happens, then Y" answers for the situations that follow from how
// Yappers works (no central server, a mailbox for direct messages, Spaces shared between
// members' devices, several devices per account, friend and file backups). Each topic is
// one group of the page; each entry is one question (`q`) and its short answer (`a`).
// Every answer is checked against the app's behaviour; see `help.test.ts` for the shape rules.

export const helpMessages = {
  title: "Help",
  description: "What happens in common situations, and what you can do.",
  topics: {
    messages: {
      title: "Messages while offline",
      entries: {
        friendOffline: {
          q: "If your friend is offline",
          a: "Your message waits in their mailbox for up to 30 days and arrives when they open Yappers. Your copy stays on your device, and Yappers keeps trying while it's open.",
        },
        youAway: {
          q: "If you were away for a while",
          a: "Direct messages sent to you wait in your mailbox for up to 30 days. Space messages come from members who are online when you return.",
        },
        spaceQuiet: {
          q: "If no one else in a Space is online",
          a: "Space messages travel between members' devices, with no server in between. New ones reach you when a member who has them comes online. A device set as the Space's mirror keeps them available.",
        },
        mailboxFull: {
          q: "If a mailbox says it's full",
          a: "You only see \"The mailbox is full.\" when that server really is out of space, not because many people signed up. Wait for its operator to free space, or switch mailbox in Settings.",
        },
        selfHostedPush: {
          q: "If you use your own mailbox server",
          a: "Wake-up push works with it too. Your server introduces itself to the push service with a message it signs, so nobody has to add it to a list. A push never carries message content.",
        },
      },
    },
    devices: {
      title: "Devices",
      entries: {
        addDevice: {
          q: "If you add a new device",
          a: "Show a code on a signed-in device: a phone scans the QR, a computer types the short code. The code works once and expires after 5 minutes. The new device then catches up on its own.",
        },
        wordsDiffer: {
          q: "If the four words don't match",
          a: "Choose \"They don't match\". Someone else may have seen your code. Start again with a new one, and keep it out of screen shares and photos.",
        },
        removeDevice: {
          q: "If you remove a device",
          a: "It's signed out and stops getting new messages, but it can't erase what it already has. Removing needs account management, which you turn on with your recovery words.",
        },
        readSync: {
          q: "If you read a chat on one device",
          a: "Your other devices show it read too, and its notifications clear there, even on a device that was offline at the time. That covers your 128 most recent channels; older ones catch up when your devices meet.",
        },
        longOffline: {
          q: "If a device was offline for a long time",
          a: "It catches up from your other devices, your mailbox and Space members once it's back. After 30 days unseen it shows as inactive, yet it can still read new messages until you remove it.",
        },
      },
    },
    backup: {
      title: "Backup and recovery",
      entries: {
        recoveryWords: {
          q: "Your recovery words",
          a: "Anyone with your 12 or 24 words controls your account, so keep them private and offline. Typing them on a Turkish keyboard works fine.",
        },
        buddies: {
          q: "What a backup buddy does",
          a: "A trusted friend keeps an encrypted copy of your friends, Spaces and settings, and you keep theirs. Neither of you can read the other's copy, and messages aren't in it. If no one checks your copy for 14 days, Yappers tells you.",
        },
        restoreWords: {
          q: "If you restore with your recovery words",
          a: "The words bring your account back. Friends, Spaces and settings come from another device, a trusted friend's backup or a backup file.",
        },
        startEmpty: {
          q: "If you choose Start empty",
          a: "You enter the account right away. Your friends keep your old backup for now, and this device's backups wait until you decide what to do with it.",
        },
        replaceEarlier: {
          q: "If Yappers asks to replace your earlier backup",
          a: "Your friends still hold the backup from before the restore. Replacing deletes it, and anything only in it is gone for good, so Yappers asks first.",
        },
        noBackup: {
          q: "If you restore without any backup",
          a: "Friends you had before Yappers last started on your old device find you again when they open Yappers within 7 days: in about a minute, or up to 6 minutes if their app was already open. A friend added after that may need a new request.",
        },
        noBackupSpaces: {
          q: "If you restore without a backup, what about your Spaces",
          a: "They come back on their own: from a record kept on your mailbox, from friends when you reconnect, or from an encrypted copy in a public directory. Each shows as possible until the Space confirms you're still a member.",
        },
        restoreServersDown: {
          q: "If Yappers' servers are down during a restore",
          a: "Friends can still bring your Spaces back when you reconnect. The public directory copy lasts about 2 hours and is refreshed by one of your online devices. In Private mode it is only sent through Yappers' own relays.",
        },
        fileBackup: {
          q: "If you use a backup file",
          a: "Export backup saves an encrypted copy of your friends, Spaces, blocks and profile. Importing adds what's missing and takes settings from the file, unless it's older than your newest backup.",
        },
      },
    },
    people: {
      title: "Friends and blocking",
      entries: {
        block: {
          q: "If you block someone",
          a: "Your friendship ends, and their requests and messages are refused. They aren't told, and your chat history stays.",
        },
        unblock: {
          q: "If you unblock someone",
          a: "You aren't friends again. Send a new request if you want to be.",
        },
        friendLimit: {
          q: "How many friends you can have",
          a: "There's no small limit: Yappers handles up to 16,384 friends. Restoring a very long list simply takes a little longer.",
        },
        requestBudget: {
          q: "If you send many friend requests",
          a: "An account can send about 200 an hour. A new account starts with fewer and gets more as it ages. Nobody has a limit on receiving requests.",
        },
        requestExpiry: {
          q: "If a friend request goes unanswered",
          a: "A request from someone you aren't connected with expires after 30 days if nobody answers it. You can send a new one any time.",
        },
        requestPreparing: {
          q: "If a request says Preparing request",
          a: "Your device is doing a little work to show the request isn't spam. It can take longer when many people are signing up. Keep the dialog open until it finishes.",
        },
        groupSize: {
          q: "How many people a group holds",
          a: "A group holds up to 1,000 people. For a bigger community, use a Space.",
        },
      },
    },
    spaces: {
      title: "Spaces",
      entries: {
        removed: {
          q: "If someone is removed from a Space",
          a: "They lose access to its channels, and invites or join links they made stop working. A new invite lets them join again.",
        },
        banned: {
          q: "If someone is banned",
          a: "They can't rejoin until they're unbanned, and invites they made earlier stop working.",
        },
        afterRemoval: {
          q: "Right after a removal",
          a: "New messages are locked away from them once an admin is online, usually within 10 minutes. Until then the channel shows a notice.",
        },
        joinHistory: {
          q: "When you join a Space",
          a: "Choose how much history to load: 7, 30 or 90 days, or all of it. Some Spaces show new members only what's sent after they join.",
        },
        joinEdge: {
          q: "If you see messages from just before you joined",
          a: "Device clocks can differ a little, so a join can include up to 5 minutes before it.",
        },
        roles: {
          q: "If an option is missing in a Space",
          a: "Your role decides it. Using the soundboard, managing sounds, managing expressions, installing apps and mirroring are separate permissions an admin can give.",
        },
        mirror: {
          q: "If you mirror a Space",
          a: "This device keeps the Space's history and files and shares them with members while Yappers is running.",
        },
        leave: {
          q: "If you leave a Space",
          a: "You lose access to its channels. Only a new invite lets you back in.",
        },
      },
    },
    apps: {
      title: "Mini apps",
      entries: {
        sealed: {
          q: "What a mini app can reach",
          a: "Mini apps run in a sealed view with no internet access. Never type your recovery words into one.",
        },
        appRoom: {
          q: "What an app room is",
          a: "A Space channel that runs one mini app for everyone in it. Someone who can install apps chooses it.",
        },
        appChange: {
          q: "If the room's app changes",
          a: "Update keeps everyone's data. Replace starts the app fresh, so what everyone did before is no longer shown.",
        },
        ledger: {
          q: "If a room is a ledger",
          a: "Every update is kept with who sent it and when. Nobody can remove past updates or start the app over.",
        },
        appArriving: {
          q: "If a room's app is still on its way",
          a: "Each device checks that the app file matches the one that was set, so everyone runs the same app. It arrives with the room.",
        },
        live: {
          q: "Live sessions",
          a: "Live sessions work in direct messages and app rooms. You can't join one while you're in a call, and a full session takes no one else.",
        },
        removeApp: {
          q: "If you remove an app from a chat",
          a: "The app and what it saved are deleted on this device only. The message stays, and the others keep their copy.",
        },
        lostAccess: {
          q: "If someone is removed or loses a permission",
          a: "They can't send new updates, but past ones stay, like messages. An update that crossed the change may stay on devices that already applied it. To clear a room, replace its app.",
        },
      },
    },
    media: {
      title: "Calls, sounds and GIFs",
      entries: {
        soundboard: {
          q: "Soundboard limits",
          a: "A Space holds up to 48 sounds, each up to 5 seconds. You can turn down or mute one person's sounds.",
        },
        windowShare: {
          q: "If a shared window looks choppy",
          a: "A covered or minimized window updates slowly. Keep it visible, or share your whole screen.",
        },
        gifs: {
          q: "Where GIFs come from",
          a: "GIFs load straight from GIPHY, so GIPHY sees your IP address. In Private mode Yappers asks first, and GIFs you receive wait until you tap them.",
        },
        stickers: {
          q: "Why stickers load on their own",
          a: "Stickers come from your friends and Spaces, not from another service, so they download by themselves.",
        },
      },
    },
    privacy: {
      title: "Privacy and accounts",
      entries: {
        privateMode: {
          q: "What Private mode changes",
          a: "Everything goes through relays, so people you talk with don't see your network address. Relays see it, but never your messages. Calls and screen shares may lose quality, and previews and wake-up push start off.",
        },
        accounts: {
          q: "If you have more than one account",
          a: "One account is open at a time; the others still notify you, and their messages wait up to 30 days. Accounts with an app password get push notifications only.",
        },
        sharing: {
          q: "If an account you're not using keeps sharing",
          a: "With Notices and sharing, it keeps its Spaces and files available to others. It pauses on battery or metered networks, and people in your Spaces may see that these accounts share a device.",
        },
      },
    },
    startup: {
      title: "Startup and time",
      entries: {
        startFresh: {
          q: "If Yappers can't read its data",
          a: "Start fresh moves the old data aside and never deletes it. You can bring back what's readable later, and delete the old folder when you're done.",
        },
        newerData: {
          q: "If a newer Yappers wrote your data",
          a: "Update the app to open it. Starting fresh instead moves that data aside.",
        },
        clock: {
          q: "If your device's clock is off",
          a: "Devices more than 5 minutes apart can't pair, and other steps can fail. Turn on automatic date and time.",
        },
      },
    },
  },
};
