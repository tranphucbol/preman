//! The desktop portal `tests/e2e/specs/follow-portal.e2e.ts` runs the app against:
//! `fake_portal <bus address> <color-scheme>`. A line on stdin changes the scheme: `2` announces
//! it as a portal does, `quiet 2` changes the answer and tells nobody. `buttons close:minimize`
//! places the window's buttons, on the left and on the right, and announces it. Each line is
//! answered with `done`, and the end of stdin ends it.

#[cfg(target_os = "linux")]
mod serve;

/// Where the buttons are before a line places them, unlike GTK's own layout in the test's box.
#[cfg(target_os = "linux")]
const BUTTONS_AT_START: &str = "close:minimize,maximize";

/// `close:minimize,maximize` as the portal's two lists of names.
#[cfg(target_os = "linux")]
fn placement(buttons: &str) -> gtk::glib::Variant {
    let names = |side: &str| -> Vec<String> {
        side.split(',')
            .filter(|name| !name.is_empty())
            .map(str::to_string)
            .collect()
    };
    let (left, right) = buttons.split_once(':').unwrap_or((buttons, ""));
    gtk::glib::prelude::ToVariant::to_variant(&(names(left), names(right)))
}

#[cfg(target_os = "linux")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use std::io::BufRead;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::{Arc, Mutex, PoisonError};

    use gtk::glib::{MainLoop, ToVariant};

    let mut args = std::env::args().skip(1);
    let address = args.next().ok_or("no bus address")?;
    let scheme = Arc::new(AtomicU32::new(args.next().ok_or("no color scheme")?.parse()?));
    let answered = scheme.clone();
    let buttons = Arc::new(Mutex::new(BUTTONS_AT_START.to_string()));
    let placed = buttons.clone();
    let keys = &[serve::COLOR_SCHEME, serve::BUTTON_PLACEMENT];
    let bus = serve::serve(&address, "ReadOne", keys, move |key| {
        Some(if key == serve::BUTTON_PLACEMENT {
            placement(&placed.lock().unwrap_or_else(PoisonError::into_inner))
        } else {
            answered.load(Ordering::SeqCst).to_variant()
        })
    })?;
    println!("listening");
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines().map_while(Result::ok) {
            if let Some(next) = line.strip_prefix("buttons ") {
                *buttons.lock().unwrap_or_else(PoisonError::into_inner) = next.to_string();
                if let Err(error) = serve::announce(&bus, serve::BUTTON_PLACEMENT, placement(next)) {
                    eprintln!("{error}");
                }
                println!("done");
                continue;
            }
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
