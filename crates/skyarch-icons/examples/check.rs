//! What a set makes of a picture: `cargo run -p skyarch-icons --example check FILE.svg` writes it as it would be kept, or
//! says why it can't be an icon.

use std::io::{self, Write};
use std::path::Path;
use std::process::ExitCode;

fn main() -> ExitCode {
    let Some(file) = std::env::args_os().nth(1) else {
        eprintln!("Usage: check FILE");
        return ExitCode::from(2);
    };
    match skyarch_icons::Picture::from_file(Path::new(&file)) {
        Ok(picture) => match io::stdout().write_all(picture.bytes()) {
            Ok(()) => ExitCode::SUCCESS,
            Err(_) => ExitCode::FAILURE,
        },
        Err(why) => {
            eprintln!("{why}");
            ExitCode::FAILURE
        }
    }
}
