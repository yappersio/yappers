//! Live requests stage signed local evidence and never create contact/UI state.
#![deny(missing_docs, warnings)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
use super::*;
impl FriendRequestIngress {
    /// Keeps bounded responder admission until fsync completes, before transport EOF.
    pub(super) async fn stage_live_request(
        &self,
        body: hub_core::friend::FriendRequestBody,
    ) -> Result<(), FriendRequestServiceError> {
        let _work = self
            .app
            .responder_work
            .admit(crate::responder_work::ResponderProtocol::FriendRequest)
            .await
            .ok_or(FriendRequestServiceError::Rejected("responder is closing"))?;
        // Decision 2026-11-22: work waits its turn at the device-wide Argon2 rate instead of being
        // refused; a full queue drops a struck sender's work first. External findings 5, A7:
        // only a request its sender signed to this account, while work is asked at all, waits
        // for a verification start; a forged one never takes a start from an honest request.
        if body.ext.work.is_some() {
            let request = body
                .request
                .decode()
                .map_err(|_| FriendRequestServiceError::Rejected("invalid live request"))?;
            if hub_crypto::mailbox::verify_live_request_signature(
                &request,
                self.recipient_manifest.id_body.account_id,
            )
            .is_err()
            {
                tracing::info!(
                    outcome = "dropped",
                    reason = "signature",
                    "friend request: live intake"
                );
                return Err(FriendRequestServiceError::Rejected("invalid live request"));
            }
            let now = self.app.message_clock().now_ms((self.clock)());
            let struck = self.app.friend_request_sender_struck(request.sender, now);
            if self.app.required_friend_request_work_bits(now) > 0
                && !self.app.admit_friend_request_verification(struck).await
            {
                tracing::info!(
                    outcome = "dropped",
                    reason = "verification_queue_full",
                    "friend request: live intake"
                );
                return Err(FriendRequestServiceError::Rejected("busy"));
            }
        }
        crate::run_store_work(|| -> Result<(), hub_store::mailbox::MailboxError> {
            // The source and work are judged once per request: a retry after a state change
            // reuses the verdict, so it neither verifies again nor strikes twice.
            let mut admitted = None;
            let mut attempts = 0;
            loop {
                let result = self.stage_current_request(&body, &mut admitted);
                attempts += 1;
                if !matches!(&result, Err(hub_store::mailbox::MailboxError::StateChanged))
                    || attempts == 3
                {
                    return result;
                }
                tracing::debug!("live request state changed before commit; rechecking");
            }
        })
        .map_err(|error| {
            tracing::info!(outcome = "dropped", reason = %error, "friend request: live intake");
            FriendRequestServiceError::Rejected("invalid live request")
        })
    }

    fn stage_current_request(
        &self,
        body: &hub_core::friend::FriendRequestBody,
        admitted: &mut Option<bool>,
    ) -> Result<(), hub_store::mailbox::MailboxError> {
        let now = self.app.message_clock().now_ms((self.clock)());
        let request = body.request.decode()?;
        let account = self.recipient_manifest.id_body.account_id;
        let repo = self.app.store().mailbox();
        let prepared = repo.prepare_live_request(account, &self.recipient, &request, now)?;
        let known = self
            .app
            .store()
            .account_views()
            .accepted_contact_since_published(account, request.sender)?;
        // 0.0.3 review A8: a replayed copy of a request already held is answered as a
        // duplicate without spending its sender's intake quota.
        let duplicate = repo.live_request_is_duplicate(&prepared)?;
        let admit = known
            || !duplicate
                && *admitted.get_or_insert_with(|| {
                    self.admits_request_source(
                        account,
                        request.sender,
                        body.ext.work.as_ref(),
                        (&request.request_id, request.created_at),
                        now,
                    )
                });
        let staged = repo.stage_live_request(prepared, admit)?;
        // Test 0.0.1 #62: every live request's intake shows in the log.
        let outcome = match staged {
            hub_store::mailbox::requests::LiveRequestStage::Staged => "staged",
            hub_store::mailbox::requests::LiveRequestStage::Duplicate => "duplicate",
            hub_store::mailbox::requests::LiveRequestStage::Refused => "dropped",
        };
        tracing::info!(
            peer = %crate::latency_trace::Short(request.sender.as_bytes()),
            outcome,
            reason = if admit { "none" } else { "request_setting_or_work" },
            "friend request: live intake"
        );
        if admit && staged == hub_store::mailbox::requests::LiveRequestStage::Staged {
            self.app.signal_mailbox_work(account);
        }
        // Foreground latest-authority admission produces the document node; EOF does not.
        Ok(())
    }
}
