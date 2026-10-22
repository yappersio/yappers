//! One headless Yappers device (see `yappers_swarm::bot`).

/// With `mem-profile`, every allocation goes through the sampling heap
/// profiler (`yappers_swarm::bot::mem_profile`).
#[cfg(feature = "mem-profile")]
#[global_allocator]
static ALLOCATOR: yappers_swarm::bot::mem_profile::Profiler =
    yappers_swarm::bot::mem_profile::Profiler;

fn main() -> std::process::ExitCode {
    yappers_swarm::bot::main_entry()
}
