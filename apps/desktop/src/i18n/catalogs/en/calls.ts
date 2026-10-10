// Catalog for DM voice calls (`docs/design/dm-calls.md`, test round 1 wave 3): the call button in a
// direct conversation's header, the incoming call card, the calling and in-call view in the
// conversation, the call panel in the nav footer, the call lines in the timeline, the quiet
// notices, the questions asked before one call ends another (`callArbiter.ts`), and the system
// notification. Mute, deafen, the voice settings and the media errors keep the voice catalog's
// words: a call is the same audio as a voice channel.

import type { DmCallDirection, DmCallOutcome } from "../../../bridge/dmCallsBridge";

export const callsMessages = {
  authorizationEnded: {
    blocked_locally: "The call ended because you blocked this person.",
    contact_ended: "The call ended because this friendship is no longer active.",
    authority_changed: "The call ended because its authorization changed.",
  },
  // No device of the callee could be rung, and one runs a build without calls.
  peerNeedsUpdate: (name: string) => `${name} needs to update Yappers for this.`,
  // The call button in the conversation header.
  startCall: (name: string) => `Start a voice call with ${name}`,
  callingThem: (name: string) => `Calling ${name}…`,
  theyAreCalling: (name: string) => `${name} is calling you`,
  inCallWith: (name: string) => `In a call with ${name}`,
  callOffline: "Calls need a connection",

  // The incoming call card.
  incomingLabel: "Incoming call",
  incomingCaption: "Incoming voice call",
  accept: "Accept",
  accepting: "Accepting…",
  decline: "Decline",
  acceptCall: (name: string) => `Accept the call from ${name}`,
  declineCall: (name: string) => `Decline the call from ${name}`,
  acceptLeaves: (channel: string) => `Accepting leaves ${channel}`,
  acceptLeavesUnknown: "Accepting leaves your voice channel",
  acceptLeavesStopsStream: (channel: string) =>
    `Accepting leaves ${channel} and stops your stream`,
  acceptLeavesUnknownStopsStream: "Accepting leaves your voice channel and stops your stream",

  // The calling and in-call view in the conversation.
  stageLabel: (name: string) => `Voice call with ${name}`,
  calling: "Calling…",
  ringing: "Ringing…",
  connecting: "Connecting…",
  inCall: "In call",
  cancelCall: "Cancel",
  cancelCallLabel: (name: string) => `Cancel the call to ${name}`,
  hangUp: "Hang up",
  hangUpLabel: (name: string) => `Hang up on ${name}`,
  peerVolumeLabel: (name: string) => `Volume for ${name}`,

  // The call panel in the nav footer.
  panelLabel: "Voice call",
  panelPlace: "Direct message",
  panelEnd: "End",
  panelCalling: (name: string) => `Calling ${name}…`,
  panelRinging: (name: string) => `Ringing ${name}…`,
  panelConnecting: (name: string) => `Connecting to ${name}…`,
  panelInCall: (name: string) => `In call with ${name}`,
  openConversation: (name: string) => `Open the conversation with ${name}`,

  // The timeline: one line per call this device made or got. A completed call names its length.
  callLine: (outcome: DmCallOutcome, direction: DmCallDirection, length: string): string => {
    const incoming = direction === "incoming";
    switch (outcome) {
      case "completed":
        return `Call, ${length}`;
      case "missed":
        return "Missed call";
      case "no_answer":
        return "No answer";
      case "declined":
        return incoming ? "You declined" : "Declined";
      case "busy":
        return incoming ? "Missed call while you were in a call" : "Busy";
      case "unavailable":
        return "Couldn't reach them";
      case "cancelled":
        return "Cancelled";
      case "answered_elsewhere":
        return "Answered on another device";
      case "failed":
        return "Call failed";
    }
  },

  // Quiet notices, in a toast.
  noticeBusyIncoming: (name: string) => `${name} called while you were in a call`,
  noticeNoAnswer: (name: string) => `${name} didn't answer`,
  noticeDeclined: (name: string) => `${name} declined the call`,
  noticeBusy: (name: string) => `${name} is in another call`,
  noticeUnavailable: (name: string) => `${name} can't be reached right now`,
  noticeMissed: (name: string) => `Missed call from ${name}`,
  noticeFailed: (name: string) => `The call with ${name} ended unexpectedly`,
  noticeAnsweredElsewhere: "You answered on another device",
  noticeVoiceLostSpace: (channel: string, space: string) =>
    `The voice call in ${channel} ended: you're no longer in ${space}.`,
  noticeVoiceLostChannel: (channel: string) =>
    `The voice call in ${channel} ended: the channel is no longer available.`,
  noticeVoiceLost: (channel: string) => `The voice call in ${channel} ended.`,
  noticeVoiceLostUnknown: "The voice call ended.",
  noticeAudioDeviceLost:
    "Your microphone or speaker stopped working. The call goes on; it reconnects when the device is back.",
  noticeAudioDeviceFallback: "Your audio device is gone. Using the system default until it's back.",
  noticeAudioDeviceBack: "Your audio device is back.",

  // The questions asked before one call ends another (`callArbiter.ts`).
  askLeaveAndCall: (channel: string, name: string) => `Leave ${channel} and call ${name}?`,
  askHangUpAndCall: (current: string, name: string) => `Hang up with ${current} and call ${name}?`,
  askCancelAndCall: (current: string, name: string) =>
    `Cancel the call to ${current} and call ${name}?`,
  askDeclineAndCall: (caller: string, name: string) =>
    `Decline the call from ${caller} and call ${name}?`,
  askLeaveDeclineAndCall: (channel: string, caller: string, name: string) =>
    `Leave ${channel}, decline the call from ${caller} and call ${name}?`,
  askCancelAndJoin: (name: string, channel: string) =>
    `Cancel the call to ${name} and join ${channel}?`,
  askHangUpAndJoin: (name: string, channel: string) =>
    `Hang up with ${name} and join ${channel}?`,
  askStopStreamAndMove: (channel: string) => `Moving stops your stream. Move to ${channel}?`,
  askDescriptionStopStream: "Your screen share ends when you leave this voice channel.",
  askAlsoStopsStream: "Your screen share stops too.",
  askDescriptionLeave: (channel: string) =>
    `You can be in one call at a time. You leave ${channel} first.`,
  askDescriptionHangUp: (current: string) =>
    `You can be in one call at a time. Your call with ${current} ends first.`,
  askDescriptionCancel: (current: string) =>
    `You can be in one call at a time. Your call to ${current} is cancelled first.`,
  askDescriptionDecline: (caller: string) =>
    `You can be in one call at a time. The call from ${caller} is declined first.`,
  askDescriptionLeaveDecline: (channel: string, caller: string) =>
    `You can be in one call at a time. You leave ${channel} and the call from ${caller} is declined first.`,
  confirmLeaveAndCall: "Leave and call",
  confirmHangUpAndCall: "Hang up and call",
  confirmCancelAndCall: "Cancel and call",
  confirmDeclineAndCall: "Decline and call",
  confirmLeaveDeclineAndCall: "Leave, decline and call",
  confirmCancelAndJoin: "Cancel and join",
  confirmHangUpAndJoin: "Hang up and join",
  confirmStopStreamAndMove: "Stop stream and move",
  unknownChannel: "this voice channel",
  askChanged: "Your call changed while you were deciding. Try again.",
  endFailed: "The current call didn't end. Try again.",
  ringGone: "That call ended before you could answer.",

  // What else the question of a destructive action ends (`callImpact.ts`): the Space's call, and a
  // person's calls. The channel is `null` while this device does not know its name.
  endsCall: (channel: string | null) =>
    channel === null ? "This ends your call." : `This ends your call in ${channel}.`,
  endsCallAndStream: (channel: string | null) =>
    channel === null
      ? "This ends your call and stops your stream."
      : `This ends your call in ${channel} and stops your stream.`,
  endsCallWith: (name: string) => `This also ends your call with ${name}.`,
  declinesCallFrom: (name: string) => `This also declines the call from ${name}.`,
  stopsWatching: (name: string) => `This also stops the stream you are watching from ${name}.`,

  // The system notification for a ring (the name is left out when message content is hidden).
  notificationTitle: (name: string) => `Incoming call from ${name}`,
  notificationTitleHidden: "Incoming call",
  notificationBody: "Open Yappers to answer or decline.",

  errorMessage: (code: string): string => {
    switch (code) {
      case "already_in_call":
        return "You're already in a call. End it first.";
      case "dm_call_not_a_contact":
        return "You can only call people you're friends with.";
      case "dm_call_network_unavailable":
      case "friend_network_unavailable":
        return "Calls need a connection, and Yappers isn't connected right now.";
      case "dm_call_unavailable":
        return "Calls aren't available right now. Try again in a moment.";
      case "dm_call_state_changed":
        return "The call state changed. Try again.";
      case "dm_call_unknown":
      case "dm_call_invalid_id":
        return "That call has ended.";
      case "dm_call_not_in_call":
        return "There's no call to change.";
      default:
        return "The call couldn't be completed.";
    }
  },
} as const;
