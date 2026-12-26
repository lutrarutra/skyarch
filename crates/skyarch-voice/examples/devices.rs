//! Lists the microphones and outputs, again each time they change: `cargo run -p skyarch-voice
//! --example devices`.

use skyarch_voice::audio::{devices, watch};

fn main() {
    let ended = watch(|| {
        println!("{:#?}", devices());
        true
    });
    println!("{ended:?}");
}
