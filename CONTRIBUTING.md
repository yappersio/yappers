# Contributing

Open an issue or discuss a proposed change before preparing a substantial
patch.

Use Rust 1.91.0, Node 24 and the OS prerequisites in [README.md](README.md).
Run `npm ci`, `npm run check` and `npm run build:web` in `apps/desktop` before
Rust checks. Run `cargo fmt --all -- --check`,
`HUB_SWARM_HOOKS_BUILD=1 cargo check --workspace --all-targets --locked`
(the swarm harness needs that marker), `cargo check -p hub-desktop --locked`, and
`cargo clippy --workspace --all-targets --locked` from the root. Helpers shared
by protocol tests can produce unused code warnings on a particular OS.
Run `cargo test -p <crate> --locked` one crate at a time. Public tests cover wire
formats, signatures, reducers, sync, admission, stored records and mailbox/net
behavior. UI changes need screenshots with synthetic data and no personal
information. Desktop unit tests run with `npm run test:unit` in `apps/desktop`.

All contributed code is released under AGPL-3.0-only. Keep third-party notices.
Do not submit credentials, private logs, recovery phrases or someone else's
work without its license. Follow [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md).

## Individual contributor license agreement

This agreement follows the structure of the
[Apache ICLA](https://www.apache.org/licenses/icla.pdf), with a copyright grant
that permits the Yappers owner to sublicense contributions commercially. It
does not transfer your copyright. The project owner must identify the legal
recipient and obtain legal review before accepting signatures. CLA Assistant
will record acceptance after the owner installs and configures it for
`yappersio/yappers`; it is not active yet. Do not publish residential addresses
or signed forms in an issue. For arrangements outside the app, contact
contact@yappers.io after it is activated.

1. **Parties and contribution.** You are the copyright owner, or a person
   authorized to act for that owner. The recipient is the Yappers project
   owner, identified by legal name in the CLA acceptance screen. A contribution
   is original material you intentionally submit for inclusion in Yappers,
   including through a pull request. Material explicitly marked as excluded
   from this agreement is not a contribution. An organization includes entities
   under common control; control means management authority or majority ownership.
2. **Copyright permission.** You grant the owner and recipients of the owner's
   distributions an irrevocable, perpetual, worldwide, nonexclusive, royalty-free
   permission to reproduce, modify, display, perform, sublicense and distribute
   your contributions and derivative works. The owner may use this permission
   under open-source or commercial terms, including for application stores.
   You retain ownership and may license your own work separately.
3. **Patents.** You grant those same recipients a perpetual, worldwide,
   nonexclusive, royalty-free patent license to make, use, sell, import and
   transfer the contribution and the project incorporating it, limited to
   claims you can license that are necessarily infringed by your contribution
   alone or combined with the project as submitted. This patent grant ends
   for a recipient who brings patent litigation alleging infringement by
   the contribution or that project, including a counterclaim.
4. **Authority.** You confirm you have authority to grant these rights. Where
   an employer or other party holds rights, obtain its permission or waiver
   or arrange a separate corporate agreement before submitting.
5. **Origin and disclosure.** Identify third-party material separately with
   its origin, permission and restrictions. Disclose known patent, copyright
   and trademark restrictions, and AI-generated material where relevant.
   Do not represent another person's work as your own original work.
6. **Support and warranties.** Contributions are provided as is, without
   warranties of title, noninfringement, merchantability or fitness, except
   where applicable law requires otherwise. You have no obligation to provide
   maintenance or support unless separately agreed in writing.
7. **Third-party submissions.** Clearly label work submitted for another
   owner, identify that owner, and supply the applicable license and authority.
   Such disclosure does not itself grant missing rights or imply acceptance.
8. **Updates and acceptance.** Notify the owner if you learn that any assurance
   above was inaccurate. Acceptance identifies your name, GitHub account,
   date and this agreement's version. The owner records that acceptance
   privately as needed and publishes only the necessary contribution status.

Agreement version: 2026-10-13. Legal recipient: to be identified by the owner
before activation. No contribution is accepted until this agreement is completed
and the contributor's authority has been verified where necessary.
