# Bounded wire targets

Authored targets, not a fuzz run or a coverage claim. Keep the existing `wire_decode`
target. The additional targets are `checkpoint_pages`, `key_bundle`,
`scoped_ops_push`, `joins`, `dm_history_reactions`, `recovery_pages` and `account_core`.
Every input is capped at 32 MiB; canonical bodies accepted by their production
decoder must re-encode exactly, including retained extension regions.
Both canonical bodies and bodies inside complete wire frames are attempted.

`RoomScopedFrame` traverses checkpoint-page/attestation, key-bundle-part,
OpsPush extension and join-link frame variants. The dedicated decoders add their
independent bodies; joins also use the real App invite/join text parsers. DM pages traverse embedded entries, with message/edit/delete/
clear/read and reaction payload bodies exercised separately. Recovery pages and
claimant paging use the explicit RecoveryClaimHeader/Page and separate
RecoveryAncestryRequest/Header/Page decoders, alongside PairingBody, holder hints
and restore locator bodies.
The account-core target covers the AL6 capability declaration, account operation
carrier, checkpoint/profile bodies and generation-bearing document descriptors.
Its capability seed comes from the byte golden in `hub-core/tests/domain.rs`.

Corpus `.seed` files reuse committed `testdata/wire-v1` body/frame hex vectors,
and the root recovery-read goldens in `testdata/wire-protocol/mailbox-recovery-vectors.txt`,
plus truncated and unknown-tag inputs. Their provenance is in each filename.
Some cross-target seeds are intentionally rejected; acceptance is not assumed.
Use only the existing locked fuzz toolchain and libfuzzer dependency. No setup,
download or invocation was performed while authoring this infrastructure.

When the owner separately authorizes a campaign, select one target and its
matching `fuzz/corpus/<target>` directory; retain crash artifacts and report the
target, seed, input bound, toolchain and elapsed work. Do not infer protocol
authorization or signature validity from canonical decoding alone.
