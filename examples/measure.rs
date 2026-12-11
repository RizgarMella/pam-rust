//! Run a command and report how long it took and the most memory it used.
//!
//! ```text
//! cargo run --release --example measure -- pam report summary plans.xml
//! ```
//!
//! The last line printed (to standard error) is
//! `MEASURE seconds=<s> peak_mb=<MB> exit=<code>`. Memory is the peak
//! resident set size the operating system records for the command (and any
//! processes it waits for). Works on Linux and macOS.

#[cfg(not(unix))]
fn main() {
    eprintln!("measure: only for Linux and macOS");
    std::process::exit(2);
}

#[cfg(unix)]
fn main() {
    use std::process::Command;
    use std::time::Instant;

    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some((program, rest)) = args.split_first() else {
        eprintln!("usage: measure COMMAND [ARGS...]");
        std::process::exit(2);
    };
    let started = Instant::now();
    let child = match Command::new(program).args(rest).spawn() {
        Ok(child) => child,
        Err(e) => {
            eprintln!("measure: cannot run {program}: {e}");
            std::process::exit(127);
        }
    };
    let mut status = 0;
    // SAFETY: wait4 only writes to the two values passed, which live until it returns.
    let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
    unsafe { libc::wait4(child.id() as libc::pid_t, &mut status, 0, &mut usage) };
    let seconds = started.elapsed().as_secs_f64();
    // Linux reports kilobytes, macOS bytes
    let peak_mb = usage.ru_maxrss as f64 / if cfg!(target_os = "macos") { 1024.0 * 1024.0 } else { 1024.0 };
    let code = if libc::WIFEXITED(status) { libc::WEXITSTATUS(status) } else { 128 + libc::WTERMSIG(status) };
    eprintln!("MEASURE seconds={seconds:.2} peak_mb={peak_mb:.1} exit={code}");
    std::process::exit(code);
}
