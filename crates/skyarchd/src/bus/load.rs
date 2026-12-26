//! `ai.skyarch.Load1` at `/ai/skyarch/Load1`: what skyarch's models, its agents' programs and skyarch itself take of the
//! computer, for the shell's panel at the bar's card. Nothing is measured but when it is asked, and nothing told.
//!
//! - `Look()` → JSON: what is taken now. `memory` is in bytes, null where it isn't known, and `about` says that it isn't
//!   exact; `processor` is in percent of the whole processor since the call before, null at the first one and after a pause of
//!   5 s: whoever shows it calls about once a second.
//!   - `has`: the computer's memory;
//!   - `voice`: for each part (`id`: `hearing`, `speaking`) `memory`, `processor` and `about`, and what
//!     `Voice::parts` has: `name`, `loaded`, `frees_in` (seconds; null while it is used), `state` (as `Voice1` has it, or
//!     `speaking`), `busy`, `problem`. Another part may come;
//!   - `agents`: for each harness that has programs running its `id`, and what these take with all they started;
//!   - `local`: skyarch's server of the models on this computer, null while it doesn't run (its `memory` is null on Apple's
//!     graphics processor, whose driver doesn't tell what the model takes): also `model` (empty if none is
//!     loaded) and `graphics`, the bytes it has of a graphics card's own memory (null where nobody says);
//!   - `skyarch`: the rest of the daemon, the shell that asks, and skyarch's other programs in the background;
//!   - `total`: the sum of these.
//! - `Free(part)` lets go of the model of a part of voice, which is loaded again when it is needed. An error
//!   while it is used.

use std::sync::Arc;

use serde_json::{Value, json};
use zbus::message::Header;
use zbus::{fdo, interface};

use crate::load::{Load, Looked, Uses};
use crate::voice::Voice;
use crate::voice::engines::Part;

pub const PATH: &str = "/ai/skyarch/Load1";

/// The object on the bus.
#[derive(Debug)]
pub struct Load1 {
    voice: Arc<Voice>,
    load: Arc<Load>,
}

impl Load1 {
    pub fn new(voice: Arc<Voice>) -> Load1 {
        Load1 {
            voice,
            load: Arc::default(),
        }
    }
}

/// What was looked at, with how the `parts` of voice stand.
fn told(looked: &Looked, parts: Vec<(Part, Value)>) -> Value {
    let of = |part: Part| looked.voice.iter().find(|(p, _)| *p == part);
    let parts = parts.into_iter().map(|(part, mut shown)| {
        let uses = of(part).map_or_else(Uses::default, |(_, uses)| *uses);
        shown["memory"] = json!(uses.memory);
        shown["processor"] = json!(uses.processor);
        shown["about"] = json!(uses.about);
        shown
    });
    let voice: Vec<Value> = parts.collect();
    let mut told = json!(looked);
    told["voice"] = json!(voice);
    told
}

#[interface(name = "ai.skyarch.Load1")]
impl Load1 {
    async fn look(
        &self,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> fdo::Result<String> {
        let shell = super::shell(&header, connection).await.ok();
        let (voice, load) = (self.voice.clone(), self.load.clone());
        let told = blocking::unblock(move || {
            let looked = load.look(shell.map(|peer| peer.pid));
            told(&looked, voice.parts())
        });
        Ok(told.await.to_string())
    }

    async fn free(&self, part: String) -> fdo::Result<()> {
        let part = Part::find(&part).ok_or_else(|| {
            fdo::Error::InvalidArgs(format!("no part of voice is called {part:?}"))
        })?;
        self.voice.free(part).map_err(fdo::Error::Failed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::load::{Agent, Local};
    use skyarch_models::Paths;

    #[test]
    fn a_look_is_told_with_how_voice_stands() {
        let uses = |memory, processor| Uses {
            memory: Some(memory),
            processor,
            about: false,
        };
        let looked = Looked {
            has: Some(16),
            voice: vec![(
                Part::Hearing,
                Uses {
                    about: true,
                    ..uses(5, Some(1.5))
                },
            )],
            agents: vec![Agent {
                id: "claude-code",
                uses: uses(7, None),
            }],
            local: Some(Local {
                model: "Qwen4".into(),
                uses: uses(9, Some(2.0)),
                graphics: None,
            }),
            skyarch: uses(1, Some(0.0)),
            total: uses(22, Some(3.5)),
        };
        let folder = tempfile::tempdir().unwrap();
        let voice = Voice::new(Paths::under(folder.path()), None, |_| ());
        let told = told(&looked, voice.parts());
        let hearing = &told["voice"][0];
        assert_eq!(hearing["id"], "hearing");
        assert_eq!(
            (&hearing["memory"], &hearing["about"]),
            (&json!(5), &json!(true))
        );
        assert_eq!(hearing["processor"], 1.5);
        assert!(hearing["loaded"].is_boolean() && hearing["busy"] == false);
        assert_eq!(told["voice"][1]["id"], "speaking");
        assert_eq!(told["voice"][1]["memory"], Value::Null);
        let agent = json!({"id": "claude-code", "memory": 7, "processor": null, "about": false});
        assert_eq!(told["agents"][0], agent);
        assert_eq!(told["local"]["model"], "Qwen4");
        assert_eq!(told["local"]["graphics"], Value::Null);
        assert_eq!(
            (&told["has"], &told["total"]["memory"]),
            (&json!(16), &json!(22))
        );
        // Nothing listens or speaks: it can be let go of, loaded or not.
        for part in Part::ALL {
            assert_eq!(voice.free(part), Ok(()));
        }
    }
}
