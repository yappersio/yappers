//! Fresh invalid offers reach the production preparation path without raising legitimate work costs.
use super::*;

#[tokio::test]
async fn invalid_solutions_over_fresh_offers_never_contribute_to_either_difficulty_signal() {
    let f = Fixture::new(58).await;
    let (request, context) = public_request(&f).await;
    let Operation::Request(request) = request else {
        unreachable!()
    };
    let signup = Signup::new(&f, 8);
    for purpose in [WorkPurpose::REQUEST, WorkPurpose::SIGNUP] {
        *f.service.shared.work.pressure(purpose).lock().unwrap() = Pressure::default();
        f.service.shared.work.record(
            purpose,
            f.clock.wall_ms - 60_000,
            std::time::Duration::from_millis(45_001),
        );
        assert_eq!(
            f.service
                .shared
                .work_bits(purpose, f.clock.wall_ms)
                .unwrap(),
            8
        );
        let binding = if purpose == WorkPurpose::REQUEST {
            hub_crypto::mailbox::request_work_binding(request.copy.as_bytes()).unwrap()
        } else {
            hub_crypto::mailbox::signup_work_binding(&signup.body).unwrap()
        };
        let context = if purpose == WorkPurpose::REQUEST {
            &context
        } else {
            &signup.context
        };
        for _ in 0..8 {
            let offer = f
                .service
                .shared
                .work_offer(context, binding.challenge(), f.clock.wall_ms, None)
                .unwrap()
                .offer;
            let mut proof = WorkProof {
                offer,
                solution: [0; 16],
                ext: Default::default(),
            };
            let verified = hub_crypto::mailbox::verify_work_offer_bindings(
                f.roster.store_id,
                f.service.shared.store().unwrap().config().endpoint_key,
                &context.remote_endpoint,
                f.clock.wall_ms,
                &binding,
                &proof,
            )
            .unwrap();
            proof.solution = (0..=u8::MAX)
                .map(|marker| [marker; 16])
                .find(|nonce| {
                    !hub_crypto::mailbox::evaluate_work_solution(&verified, nonce).unwrap()
                })
                .unwrap();
            let result = if purpose == WorkPurpose::SIGNUP {
                signup.prepare(&f, &proof)
            } else {
                let mut request = request.clone();
                request.admission = CanonicalBytes::from_value(&Admission {
                    kind: AdmissionKind::WORK,
                    payload: BoundedBytes::new(encode_canonical_body(&proof).unwrap()).unwrap(),
                    ext: Default::default(),
                })
                .unwrap();
                f.service.shared.prepare(
                    &Operation::Request(request),
                    context,
                    FrameKind::REQUEST_PUT,
                    crate::mailbox::scheduler::Source::Relayed,
                )
            };
            assert!(matches!(result, Err(StoreError::Denied)));
        }
        assert_eq!(
            f.service
                .shared
                .work
                .pressure(purpose)
                .lock()
                .unwrap()
                .busy_ms,
            0
        );
        assert_eq!(
            f.service
                .shared
                .work_bits(purpose, f.clock.wall_ms)
                .unwrap(),
            8
        );
    }
    f.close().await;
}
