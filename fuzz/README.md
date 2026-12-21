# Bounded wire targets

Authored targets, not a fuzz run or a coverage claim. Keep the existing `wire_decode`
target. The additional targets are `checkpoint_pages`, `key_bundle`,
`scoped_ops_push`, `joins`, `dm_history_reactions`, `dm_history_share`, `recovery_pages`,
`account_core`,
`voice_audio_hello`, `profile_photo`, `backup_buddy`, `join_preview`, `mailbox_request`
and `sound_clip`.
Every input is capped at 32 MiB; canonical bodies accepted by their production
decoder must re-encode exactly, including retained extension regions.
Both canonical bodies and bodies inside complete wire frames are attempted.

`RoomScopedFrame` traverses checkpoint-page/attestation, key-bundle-part,
OpsPush extension and join-link frame variants. The dedicated decoders add their
independent bodies; joins also use the real App invite/join text parsers. DM pages traverse embedded entries, with message/edit/delete/
read and reaction payload bodies exercised separately. Recovery pages and
claimant paging use the explicit RecoveryClaimHeader/Page and separate
RecoveryAncestryRequest/Header/Page decoders, alongside PairingBody, holder hints
and restore locator bodies.
The account-core target covers the AL6 capability declaration, account operation
carrier, checkpoint/profile bodies and generation-bearing document descriptors.
Its capability seed comes from the byte golden in `hub-core/tests/domain.rs`.

Audit item G-FUZZ added one target for each of five inbound surfaces:

- `voice_audio_hello`: the voice-link handshake (hello, proof, ready, and every
  `VoiceLinkFrame`, which a handshake read falls back to for a close or unknown control)
  and the live-audio handshake (hello, proof, ready, deny, receiver report), plus the
  decrypted `AudioAccept`.
- `profile_photo`: the photo request and response, and the container header walk
  (`inspect_small_avatar`: PNG chunks, RIFF WebP chunks, JPEG markers) every small avatar
  passes before any pixel decode; no image library is fuzzed. An accepted response's image
  must pass the same walk, and an accepted image must be addressable.
- `backup_buddy`: the MEET, OFFER and RETRIEVE request, the response, file chunks and the
  nested trust and retrieve statements; an accepted request carries exactly its kind's
  fields, as the responder's `answer` assumes.
- `join_preview`: the join-link preview request and response; a preview is carried exactly
  when the link is open.
- `mailbox_request`: the current MailboxFrame carrier, its exact re-encoding,
  and registry-directed payload validation for all eighteen request and reply
  kinds, including bare and framed payloads.
- `sound_clip`: the strict stored-clip decoder and the upload path
  (`prepare_sound_clip`), whose accepted results must stay inside the
  duration, encoded-byte and source-byte bounds.

Their seeds: `voice-link-vectors-*` and `profile-photo-vectors-*` from `testdata/wire-v1`;
`audio-session-tests-*` from the hex goldens in `hub-core/tests/audio_session.rs`;
`golden-vectors-*`, `mailbox-recovery-vectors-*` and `mailbox-request-policy-vectors-*`
from `testdata`; and encodings of unit-test fixtures: `mailbox-tests-all-records-*`
(every role and operation of `all_records` in `hub-core/tests/mailbox.rs`, pinned there by
a golden digest), `room-join-preview-tests-*` (`request` and `preview` in
`room_join_preview.rs`), `account-backup-buddy-tests-*` (the `trust` fixture and markers of
`account_backup_buddy.rs` as MEET, OFFER and RETRIEVE requests, two responses and a chunk)
and `profile-avatar-tests-*.image` (the PNG, WebP and JPEG builders of
`profile_avatar.rs`). `sound_clip` starts from a synthetic 100 ms 48 kHz mono
WAV and its truncated header. A `.wire` seed is the same body inside a complete
frame of its message type.

Building on Windows (MSVC) needs `RUSTFLAGS=-Clink-arg=/FORCE:UNRESOLVED`: cargo-fuzz
links every crate with `/include:main`, and `irpc`, `iroh-gossip` and `iroh-relay`
(dependencies of `hub-app`) also build a `cdylib`, whose link otherwise fails on the
unresolved `main`; the fuzz executables take `main` from libFuzzer and link with nothing
unresolved. On the Windows host they were built on, the executables do not run: with
AddressSanitizer the MSVC 14.29 runtime fails to initialize (`STATUS_DLL_INIT_FAILED`), and
with `-s none` libFuzzer faults in `VCRUNTIME140.dll` before it loads a corpus, old and new
targets alike.

Linux is the fuzz host. Corpus runs happen in the `fuzz-corpus` CI job (owner-dispatched
full CI runs and full validation called by an owner-dispatched release), which runs `scripts/fuzz-corpus.sh`: it builds every target
with the pinned toolchain and runs each once over a copy of its `fuzz/corpus/<target>`
with `-runs=0`, executing every seed without mutating. The same script runs on any Linux
or macOS host with that toolchain and cargo-fuzz installed.

Corpus `.seed` files reuse committed `testdata/wire-v1` body/frame hex vectors, the DM history
share goldens in `testdata/wire/dm-history-share-vectors.txt`,
and the root recovery-read goldens in `testdata/wire-protocol/mailbox-recovery-vectors.txt`,
plus truncated and unknown-tag inputs. Their provenance is in each filename.
Some cross-target seeds are intentionally rejected; acceptance is not assumed.
Use only the existing locked fuzz toolchain and libfuzzer dependency; nothing is
downloaded. No fuzzing campaign has run.

When the owner separately authorizes a campaign, select one target and its
matching `fuzz/corpus/<target>` directory; retain crash artifacts and report the
target, seed, input bound, toolchain and elapsed work. Do not infer protocol
authorization or signature validity from canonical decoding alone.
