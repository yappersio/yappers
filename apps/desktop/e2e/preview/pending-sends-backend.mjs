// Dev-only fixture for the existing UI's durable-send bridge. No persistence,
// networking or delivery guarantee: a reload starts a new preview world.
export function createPendingSendsBackend() {
  const rows = new Map();
  const commands = {
    pending_sends_list: () => structuredClone([...rows.values()]),
    pending_sends_put: ({requestId,intent}) => {
      if (!rows.has(requestId)) rows.set(requestId, {requestId,intent,state:'queued',errorCode:null,createdAtMs:Date.now()});
      return null;
    },
    pending_sends_mark: ({requestId,failed,errorCode}) => {
      const row = rows.get(requestId);
      if (!row) return false;
      row.state = failed ? 'failed' : 'queued';
      row.errorCode = failed ? errorCode : null;
      return true;
    },
    pending_sends_discard: ({requestId}) => rows.delete(requestId),
  };
  return {
    handles: command => Object.hasOwn(commands,command),
    invoke: (command,args) => commands[command](args ?? {}),
    committed: requestId => rows.delete(requestId),
  };
}
