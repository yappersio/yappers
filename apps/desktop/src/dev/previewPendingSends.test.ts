import { describe, expect, it } from 'vitest';
import {createPendingSendsBackend} from '../../e2e/preview/pending-sends-backend.mjs';

describe('preview durable-send records',()=>{
  it('keeps each intent once, copies reads and retains failure state until retry or commit',()=>{
    const backend=createPendingSendsBackend();
    backend.invoke('pending_sends_put',{requestId:'qa',intent:'original'});
    backend.invoke('pending_sends_put',{requestId:'qa',intent:'replacement'});
    expect(backend.invoke('pending_sends_list')).toMatchObject([{requestId:'qa',intent:'original',state:'queued',errorCode:null}]);
    const read=backend.invoke('pending_sends_list');
    if(!Array.isArray(read))throw new Error('Expected records');
    read[0]!.intent='mutated outside';
    backend.invoke('pending_sends_mark',{requestId:'qa',failed:true,errorCode:'offline'});
    expect(backend.invoke('pending_sends_list')).toMatchObject([{intent:'original',state:'failed',errorCode:'offline'}]);
    backend.invoke('pending_sends_mark',{requestId:'qa',failed:false,errorCode:'ignored'});
    expect(backend.invoke('pending_sends_list')).toMatchObject([{state:'queued',errorCode:null}]);
    backend.committed('qa');
    expect(backend.invoke('pending_sends_list')).toEqual([]);
  });
  it('isolates worlds and never recreates a discarded or committed record',()=>{
    const backend=createPendingSendsBackend();
    backend.invoke('pending_sends_put',{requestId:'qa',intent:'draft'});
    expect(createPendingSendsBackend().invoke('pending_sends_list')).toEqual([]);
    expect(backend.invoke('pending_sends_discard',{requestId:'qa'})).toBe(true);
    expect(backend.invoke('pending_sends_mark',{requestId:'qa',failed:true,errorCode:'late'})).toBe(false);
    expect(backend.invoke('pending_sends_list')).toEqual([]);
  });
});
