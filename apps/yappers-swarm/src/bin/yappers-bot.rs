//! One headless Yappers device (see `yappers_swarm::bot`).

/// With `mem-profile`, every allocation goes through the sampling heap
/// profiler (`yappers_swarm::bot::mem_profile`), over mimalloc with
/// `mimalloc`.
#[cfg(feature = "mem-profile")]
#[global_allocator]
static ALLOCATOR: yappers_swarm::bot::mem_profile::Profiler =
    yappers_swarm::bot::mem_profile::Profiler;

/// With `mimalloc` alone, the bots run the app's opt-in allocator (see the
/// desktop main.rs).
#[cfg(all(feature = "mimalloc", not(feature = "mem-profile")))]
#[global_allocator]
static ALLOCATOR: mimalloc::MiMalloc = mimalloc::MiMalloc;

fn main() -> std::process::ExitCode {
    #[cfg(feature = "mimalloc")]
    hub_desktop_lib::tune_mimalloc();
    yappers_swarm::bot::main_entry()
}
