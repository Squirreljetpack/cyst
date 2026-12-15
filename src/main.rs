use mimalloc::MiMalloc;

#[global_allocator]
static GLOBAL: MiMalloc = MiMalloc;

fn main() {
    // Classic Unix behavior: die with SIGPIPE when a downstream reader closes.
    #[cfg(unix)]
    unsafe {
        let _ = nix::sys::signal::signal(
            nix::sys::signal::Signal::SIGPIPE,
            nix::sys::signal::SigHandler::SigDfl,
        );
    }

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("Failed to build Tokio runtime");

    let code = match runtime.block_on(cyst::run()) {
        Ok(code) => code,
        Err(err) => {
            eprintln!("cyst: {err:#}");
            1
        }
    };

    // Bound teardown so abandoned blocking I/O cannot stall terminal return.
    runtime.shutdown_timeout(std::time::Duration::from_millis(50));

    if code != 0 {
        std::process::exit(code);
    }
}
