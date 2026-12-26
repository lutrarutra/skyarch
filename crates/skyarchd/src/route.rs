//! Who answers a request the grammar leaves over: skyarch's own agent or a harness, as chosen for
//! its chat.
//!
//! What is on the screen goes to whoever answers, and some of them are paid, so the choice is the
//! person's and never another in its place: a harness that can't answer, or a choice that can't be
//! read, is an error the chat shows. It holds by construction. The grammar's part of a request
//! ([`crate::agent::by_grammar`]) has no model to ask, and skyarch's own models are opened only with
//! an [`Own`] ([`crate::model::Models::open`]), which only this module makes, and only for a chat
//! whose choice is skyarch's own.

use skyarch_models::agents::SKYARCH;

use crate::harness::{self, ChatChoice};
use crate::model::Wanted;

/// Who answers.
#[derive(Debug)]
pub enum Route {
    /// skyarch's own agent.
    Own(Own),
    /// A harness (Claude Code, Codex, Pi, OpenCode, Antigravity), with this model and effort.
    Harness(ChatChoice),
}

impl Route {
    /// The agent's ID, and the model and the effort chosen for it, if they were.
    pub fn who(&self) -> (&'static str, Option<&str>, Option<&str>) {
        let (id, model, effort) = match self {
            Route::Own(own) => (SKYARCH, &own.wanted.model, &own.wanted.effort),
            Route::Harness(choice) => (choice.agent.id, &choice.model, &choice.effort),
        };
        (id, model.as_deref(), effort.as_deref())
    }
}

/// The word that skyarch's own agent answers a request, without which its model can't be had
/// ([`crate::model::Models::open`]).
#[derive(Debug)]
pub struct Own {
    wanted: Wanted,
}

impl Own {
    /// The model and effort it answers with.
    pub fn wanted(&self) -> &Wanted {
        &self.wanted
    }
}

/// Who answers a request in the conversation `chat`: as `chosen` when it was asked, if that was told,
/// else as chosen for the chat now. The error says why nobody does.
pub fn route(
    chat: Option<&str>,
    chosen: Option<Result<ChatChoice, String>>,
) -> Result<Route, String> {
    chosen.unwrap_or_else(|| harness::chat_choice(chat)).map(of)
}

fn of(choice: ChatChoice) -> Route {
    if choice.agent.is_harness() {
        Route::Harness(choice)
    } else {
        Route::Own(Own {
            wanted: Wanted {
                model: choice.model,
                effort: choice.effort,
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use skyarch_models::agents::AGENTS;

    use super::*;

    #[test]
    fn a_request_goes_to_whom_it_was_asked_of() {
        let answers = |chosen| match route(Some("chat-late"), chosen) {
            Ok(Route::Own(own)) => own.wanted().model.clone(),
            other => panic!("{other:?}"),
        };
        let pick = |model| harness::choose_for_chat("chat-late", "skyarch", model, "").unwrap();
        let asked = pick("local/one");
        // Picked after it was sent, and before it is taken up.
        let _ = pick("local/two");
        assert_eq!(answers(Some(asked)).as_deref(), Some("local/one"));
        assert_eq!(answers(None).as_deref(), Some("local/two"));
        let nobody = route(Some("chat-late"), Some(Err("unreadable".into())));
        assert_eq!(nobody.unwrap_err(), "unreadable");
    }

    #[test]
    fn a_harness_chat_never_gets_skyarchs_own_model() {
        for agent in AGENTS {
            for model in [None, Some("anthropic/claude-haiku-4-5".to_owned())] {
                let choice = ChatChoice {
                    agent,
                    model: model.clone(),
                    effort: Some("high".into()),
                };
                match of(choice.clone()) {
                    Route::Harness(asked) => {
                        assert!(agent.is_harness());
                        assert_eq!(asked, choice);
                    }
                    Route::Own(own) => {
                        assert!(!agent.is_harness());
                        let asks = Wanted {
                            model: model.clone(),
                            effort: Some("high".into()),
                        };
                        assert_eq!(*own.wanted(), asks);
                    }
                }
            }
        }
    }
}
