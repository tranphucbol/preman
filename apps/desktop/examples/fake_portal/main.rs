//! The desktop portal `tests/e2e/specs/follow-portal.e2e.ts` runs the app against:
//! `fake_portal <bus address> <color-scheme>`. A line on stdin changes the scheme: `2` announces
//! it as a portal does, `quiet 2` changes the answer and tells nobody. Each line is answered with
//! `done`, and the end of stdin ends it.

#[cfg(target_os = "linux")]
mod serve;

#[cfg(target_os = "linux")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use std::io::BufRead;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU32, Ordering};

    use gtk::glib::{MainLoop, ToVariant};

    let mut args = std::env::args().skip(1);
    let address = args.next().ok_or("no bus address")?;
    let scheme = Arc::new(AtomicU32::new(args.next().ok_or("no color scheme")?.parse()?));
    let answered = scheme.clone();
    let bus = serve::serve(&address, "ReadOne", move || {
        Some(answered.load(Ordering::SeqCst).to_variant())
    })?;
    println!("listening");
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines().map_while(Result::ok) {
            let (quiet, value) = match line.strip_prefix("quiet ") {
                Some(value) => (true, value),
                None => (false, line.as_str()),
            };
            let Ok(value) = value.parse() else {
                eprintln!("not a color scheme: {line}");
                continue;
            };
            scheme.store(value, Ordering::SeqCst);
            if !quiet && let Err(error) = serve::announce(&bus, serve::COLOR_SCHEME, value) {
                eprintln!("{error}");
            }
            println!("done");
        }
        std::process::exit(0);
    });
    MainLoop::new(None, false).run();
    Ok(())
}

/// Only Linux has the portal.
#[cfg(not(target_os = "linux"))]
fn main() {}
