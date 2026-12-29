//! Checks how a model gives positions, as Settings does, without a catalog or a daemon: for the table in
//! `skyarch_model::tested`. With a hosted model it costs up to 36 requests, whose key is in `OPENAI_API_KEY`.
//!
//! ```sh
//! cargo run -p skyarch-models --example positions -- https://api.openai.com gpt-6-luna
//! cargo run -p skyarch-models --example positions -- http://127.0.0.1:8080 qwen3-vl-4b
//! ```

use skyarch_model::{ChatClient, Style, TurnModel};
use skyarch_models::positions;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut given = std::env::args().skip(1);
    let (Some(url), Some(model)) = (given.next(), given.next()) else {
        return Err("positions URL MODEL".into());
    };
    let key = std::env::var("OPENAI_API_KEY").ok();
    let asked = |coordinates| {
        let mut client = ChatClient::new(&url, &model);
        if url.contains("api.openai.com") {
            client = client.with_style(Style::OpenAi);
        }
        if let Some(key) = &key {
            client = client.with_key(key);
        }
        let client = client.with_coordinates(coordinates);
        Ok(Box::new(client) as Box<dyn TurnModel>)
    };
    let checked = positions::check(asked, |requests| {
        eprint!("\r{} requests", requests + 1);
        true
    })?;
    eprintln!();
    println!(
        "{model}: of {} places {} in thousandths, {} in pixels, untold {:?}: {:?}",
        checked.of,
        checked.thousandths,
        checked.pixels,
        checked.untold,
        checked.found()
    );
    Ok(())
}
