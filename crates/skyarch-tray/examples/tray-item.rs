//! A made-up background app for the bar's tray, to look at how it is shown:
//!
//! ```text
//! tray-item good       an icon with a tooltip and a menu
//! tray-item white      an icon in white alone, as made for a dark bar
//! tray-item attention  asks to be looked at, again each half a minute
//! tray-item menu       has nothing but a menu
//! tray-item posing     says it's skyarch's network icon, with markup and turned text
//! tray-item long       names and a menu far too long
//! tray-item broken     a picture that isn't what it says
//! tray-item flood      says all the time that it changed
//! tray-item hangs      answers once and then never again
//! tray-item many       more icons than one program may have
//! ```
//!
//! It says what is done to it, and goes with Ctrl C.

#[path = "../tests/program/mod.rs"]
mod program;

use std::time::Duration;

use program::{ITEM, Program, Says, square};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let kind = std::env::args().nth(1).unwrap_or_else(|| "good".into());
    let mut says = Says {
        id: format!("tray-item-{kind}"),
        ..Says::default()
    };
    match kind.as_str() {
        "good" | "flood" | "hangs" | "many" | "attention" => (),
        "white" => says.pixmaps = vec![square(64, [255; 4])],
        "menu" => (says.only_menu, says.activates) = (true, false),
        "posing" => {
            says.title = "Network".into();
            says.id = "skyarch".into();
            says.icon_name = "lucide-wifi-symbolic".into();
            says.tooltip = ("Wi-Fi".into(), "\u{202e}<a href='x'>drowssap</a>".into());
        }
        "long" => {
            says.title = "A name that doesn't end ".repeat(500);
            says.tooltip.1 = "words ".repeat(5000);
            says.label = "far too long for a bar".into();
            says.more = 5000;
        }
        "broken" => says.pixmaps = vec![(30_000, 30_000, vec![1; 64])],
        other => return Err(format!("no such kind: {other}").into()),
    }
    let mut programs = Vec::new();
    for _ in 0..if kind == "many" { 10 } else { 1 } {
        let program = Program::new(None, says.clone())?;
        program.register(ITEM)?;
        programs.push(program);
    }
    let program = &programs[0];
    println!("{kind}: there");
    std::thread::sleep(Duration::from_secs(2));
    match kind.as_str() {
        "flood" => loop {
            program.tell();
        },
        "hangs" => program.change(|says| says.hangs = true),
        "attention" => loop {
            program.change(|says| says.status = "NeedsAttention".into());
            let quiet = Duration::from_secs(30);
            let since = std::time::Instant::now();
            while let Some(left) = quiet.checked_sub(since.elapsed()) {
                let Ok(done) = program.done.recv_timeout(left) else {
                    break;
                };
                println!("{done}");
                program.change(|says| says.status = "Active".into());
            }
        },
        _ => (),
    }
    for done in &program.done {
        println!("{done}");
    }
    Ok(())
}
