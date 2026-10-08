# Authored chaos cases

`chaos.rs` uses two actual LabDevices, real scoped-session runtimes and the
existing MemoryNetwork fault controls. It is infrastructure authored without a run.
It checks both new partition messages, two skewed-clock messages plus a corrected
one, three messages authored during three virtual offline days, both concurrent
admin operations and equal projections, and malformed/fork/replay admission.

The days-offline case covers scoped sync and a real store reopen. It does **not**
claim mailbox delivery. LabDevice reopen is **not** device-loss recovery.

`chaos_recovery.rs` adds the missing narrow test-only account bridge. It installs
the exact same authenticated resolver fixture authority in a real HubApp, uses a
real retained local MailboxService and real ALPN proof/publication/submit/fetch/
lease acknowledgement, and uses MemoryNetwork **only** for room traffic.

- Device loss closes the original app/endpoint and creates a fresh pending word
  restore. AccountRestoreRuntime must report Ready after publication/inbox work.
  A holder explicitly supplies a known authorized room's signed history, then the
  restored owner authors a new operation and its peer must receive it over sync.
  This does not assert automatic private Space-list or encrypted backup recovery.
- Offline custody submits an encrypted packet through ALPN while the recipient
  app is closed, checks retention at +3 days through the production prune API,
  reopens and fetches/acks through ALPN, verifies exact decrypted bytes, and
  catches up an admin operation actually authored while it was offline.
  Protocol authentication still uses real wall time; +3 days is the explicit
  retention-maintenance clock, not a claim of three days of real elapsed time.

All cases are authored without execution. The hybrid boundary is explicit rather
than described as an entirely in-memory account/mailbox transport.
