//! The bot swarm orchestrator (see `yappers_swarm::orch` and
//! `docs/operations/bot-swarm.md`).

fn main() -> std::process::ExitCode {
    yappers_swarm::orch::main_entry()
}
