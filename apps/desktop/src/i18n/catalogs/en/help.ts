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
        wake: {
          q: "If a wake-up notification arrives",
          a: "It only says that a message or a call is waiting. It carries no sender, text, unread count or link; Yappers fetches the copy from your mailbox and opens it on your device.",
        },
        delivery: {
          q: "If a message says Sent but not Delivered",
          a: "Sent means your mailbox took the copy or a direct connection accepted it. Delivered means one of their devices confirmed it arrived. Read comes from a mailbox receipt; a direct friend receipt has no Read.",
        },
        editDelete: {
          q: "If you edit or delete a message",
          a: "An edit replaces the text for everyone and the newest edit wins. Delete removes the message on the other side too when the change reaches it, though a device that already has it may keep it until then.",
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
        deviceLimit: {
          q: "If you add a 33rd device",
          a: "An account can have 32 active devices at once. Remove one you no longer use before pairing another; the old device can't erase what it already has.",
        },
        removeCleanup: {
          q: "If you remove a device, can you delete what it sent",
          a: "Removal stops it getting anything new but can't erase what it already holds. The dialog can delete messages it sent in the last hour, day or week, for everyone, in paced batches.",
        },
        historyMissing: {
          q: "If a new device shows no old messages",
          a: "Message history lives on devices, not a server, so a new device with no other device online starts empty. In a chat, Request history asks that friend to share their copy; they approve once, and the access lasts 7 days.",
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
        restoreMessages: {
          q: "If you restore with your words, do messages come back",
          a: "The words restore your account, not your chats. Messages come back only if another device, a friend who shares the history, or a Space member still has them; a backup file contains none.",
        },
        backupSize: {
          q: "If you wonder how big a backup is",
          a: "A backup file is at most 16 MiB. It holds friends, Spaces, blocks, profile and settings, never messages or attachments, and it is padded so its size doesn't show how many you have.",
        },
        buddyMutual: {
          q: "If a friend wants to keep your backup",
          a: "You must trust each other: one-way trust only exchanges statements, and no file moves. When checked, your buddy proves it holds the exact copy.",
        },
        revealWords: {
          q: "If you show your recovery words",
          a: "Yappers asks for your app password, or for your device's own confirmation if you haven't set one. A web page or screen share can't approve it.",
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
        ignored: {
          q: "If you ignore a friend request",
          a: "Ignoring hides the request and files that person's new requests silently for 7 days. You can still accept it from the Ignored list, or remove it so they can ask again.",
        },
        perSender: {
          q: "If one person keeps sending you requests",
          a: "Your mailbox takes up to 6 requests an hour from the same person, or 32 through your invite link; more from them are refused until the next hour. It counts each sender on their own, so one spammer never blocks anyone else from reaching you.",
        },
        strikes: {
          q: "If you send requests too fast",
          a: "Going over the rate or faking the spam check adds a strike. Each strike halves your hourly request limit for the rest of that UTC day, down to one; an honest request below the work level is only dropped.",
        },
        friendCode: {
          q: "If a friend code stops working",
          a: "A short friend code lasts 24 hours and changes daily. Your permanent code or QR works until you change it.",
        },
        safetyWords: {
          q: "If you want to be sure a friend is really them",
          a: "Open their profile and choose Verify safety words. Compare both rows of six words in person or on a call. If they match, nobody swapped their account key; if not, don't trust that chat and check how you got their code.",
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
        memberLimit: {
          q: "If a Space gets very large",
          a: "A Space holds up to 5,000 members, and a group up to 1,000. For a larger community, split it into more than one Space.",
        },
        joinPolicy: {
          q: "If a Space link won't let you in",
          a: "A Space can be invite-only, ask a member to approve each link join, or let anyone with the link in. Links can also expire, have a use limit, or need approval; ask a member for a fresh one.",
        },
        ownership: {
          q: "If the owner hands over a Space",
          a: "The Space moves only when the chosen person accepts. If two people accept at once, it has no owner until all but one step back.",
        },
        mirrorLimit: {
          q: "If you change a mirror's storage limit",
          a: "A mirrored Space keeps files up to 25 GB by default; you can set 1 GB or more, or unlimited. One device can mirror up to 256 Spaces, and only while Yappers is running.",
        },
        spaceCap: {
          q: "If you reach the Space directory limit",
          a: "An account's Space directory holds up to 1,024 Spaces at once. When it is full, creating or joining another is refused; leave a Space first. Spaces you have not opened in a while sleep in the background and cost almost nothing.",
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
        polls: {
          q: "If you make a poll",
          a: "A poll has 2 to 10 options, a 300-character question and 80-character options. Votes can be changed or withdrawn, and each person has one current vote.",
        },
        appSize: {
          q: "If a mini app is too large",
          a: "A mini app file can be up to 10 MiB. Bigger ones are refused before they are added.",
        },
        asksForWords: {
          q: "If a mini app asks for your recovery words",
          a: "It is a scam. A mini app never needs your recovery words, password or card details. Close it and report it to the person who sent it.",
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
        callSize: {
          q: "If a call gets very large",
          a: "A call holds up to 75 people. Video and screen share use the same call.",
        },
        callRing: {
          q: "If a call isn't answered",
          a: "A direct call rings for 30 seconds; one device's dial gives up after 15 seconds. A call can last up to 24 hours, and Yappers doesn't record calls.",
        },
      },
    },
    files: {
      title: "Files and photos",
      entries: {
        receivedFile: {
          q: "If you receive a file",
          a: "Yappers checks the type and dangerous extensions, re-encodes images, and checks archives for entries that could run or escape. It isn't an antivirus, so don't open files you don't trust.",
        },
        photoMetadata: {
          q: "If you send a photo",
          a: "Yappers strips location and other hidden details from photos, and from documents, audio and video by default. If a format can't be cleaned, it tells you and you decide whether to send.",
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
        inactiveModes: {
          q: "If you keep an unused account signed in",
          a: "By default it runs in the background for messages, calls and notices. Notices and sharing also serves its Spaces and files; Off leaves only push notifications. On a phone, only the open account runs.",
        },
        appLock: {
          q: "If you lock Yappers",
          a: "With an app password, Yappers starts locked and nothing connects until you unlock. Locking it later keeps sync, calls and transfers running, but notifications stop showing content.",
        },
      },
    },
    privacyServers: {
      title: "Privacy and servers",
      entries: {
        serversSee: {
          q: "If you wonder what Yappers' servers see",
          a: "Relays see connections, addresses and timing, but not messages or files. The mailbox sees envelope details such as size and timing, not what's inside. The push service sees your device token and whether a message or call is waiting.",
        },
        standardPrivate: {
          q: "If you compare Standard and Private mode",
          a: "Standard tries a direct connection, which shows your network address to the other device. Private skips public paths and shares only local addresses on your own Wi-Fi; everything else goes through relays you trust.",
        },
        publicFallback: {
          q: "If our relays are unreachable",
          a: "In Standard mode Yappers waits 45 seconds, checks its own relays, and if none answers, borrows public relays as a last resort. It leaves them as soon as one of its own relays answers. Private mode never uses them.",
        },
        ownRelay: {
          q: "If you run your own relay",
          a: "You can add up to three relays of your own and use them instead of the defaults. A relay suggested by a Space is used only after you trust that Space.",
        },
      },
    },
    limits: {
      title: "Limits",
      entries: {
        messageLength: {
          q: "If a message is very long",
          a: "A message can hold up to 4,000 characters, including captions and edits. Longer text is refused before it is sent.",
        },
        fileSize: {
          q: "If a file is very large",
          a: "A file can be up to 64 GiB. Yappers splits it into 1 MiB encrypted pieces and checks each piece as it downloads.",
        },
        messageRate: {
          q: "If you send messages very fast",
          a: "In a Space channel, one person can send 5 new messages in 5 seconds. Slow mode can be stricter.",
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
