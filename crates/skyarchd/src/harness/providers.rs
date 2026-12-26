//! What Pi and OpenCode have in common: neither has models of its own, but those of the providers
//! the person signs in to, each with an account or an API key.

use super::probe::{Account, Info, ModelInfo, Provider};
use crate::limits::{Billing, Reading};

/// A provider that is signed in to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignedInTo {
    pub id: String,
    /// For people.
    pub name: String,
    /// Its requests are of a plan, rather than paid by use.
    pub plan: bool,
    /// Its terms allow the sign-in to be used here.
    pub allowed: bool,
}

impl SignedInTo {
    fn billing(&self) -> &'static str {
        if self.plan {
            "your plan"
        } else {
            "paid by use"
        }
    }
}

/// A model of a provider's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Offered {
    pub provider: String,
    pub id: String,
    pub name: String,
    pub efforts: Vec<String>,
    /// Whether it sees pictures, where the agent says.
    pub pictures: Option<bool>,
}

/// What an agent offers: the models of every provider signed in to, and the one it would take
/// itself (its provider and ID).
#[derive(Debug, Default)]
pub struct Offer {
    pub models: Vec<Offered>,
    pub default: Option<(String, String)>,
    pub providers: Vec<SignedInTo>,
    /// All it is signed in to, also what can't be used.
    pub accounts: Vec<Account>,
    /// Why models are missing, if some are for another reason than Anthropic's terms.
    pub note: Option<String>,
}

impl Offer {
    fn provider(&self, id: &str) -> Option<&SignedInTo> {
        self.providers.iter().find(|p| p.id == id)
    }

    /// Tells it for the window and the picker.
    pub fn tell(&self, info: &mut Info) {
        let refused = self.providers.iter().any(|p| !p.allowed);
        let refused = refused.then(|| no_plan(&info.name));
        let notes: Vec<String> = self.note.clone().into_iter().chain(refused).collect();
        info.note = Some(notes.join(" ")).filter(|note| !note.is_empty());
        let usable: Vec<&SignedInTo> = self.providers.iter().filter(|p| p.allowed).collect();
        info.models = self
            .models
            .iter()
            .filter_map(|model| {
                let provider = self.provider(&model.provider).filter(|p| p.allowed)?;
                let is = |(of, id): &(String, String)| *of == model.provider && *id == model.id;
                Some(ModelInfo {
                    id: format!("{}/{}", model.provider, model.id),
                    // Several offer the same.
                    name: if usable.len() > 1 {
                        format!("{} · {}", model.name, provider.name)
                    } else {
                        model.name.clone()
                    },
                    description: format!("{}, {}", provider.name, provider.billing()),
                    efforts: model.efforts.clone(),
                    pictures: model.pictures,
                    // OpenCode passes them on; whether the model reads them, it says itself.
                    pdf: info.id == skyarch_models::opencode::ID,
                    default: self.default.as_ref().is_some_and(is),
                })
            })
            .collect();
        // Signed in all the same when nothing of it can be used: the note says why.
        let signed_in = !info.models.is_empty() || !self.accounts.is_empty() || info.note.is_some();
        info.signed_in = Some(signed_in);
        info.accounts = self.accounts.clone();
        info.providers = usable
            .iter()
            .filter(|p| !p.plan)
            .map(|p| Provider {
                id: p.id.clone(),
                name: p.name.clone(),
                ..Provider::default()
            })
            .collect();
        let accounts: Vec<String> = usable
            .iter()
            .map(|p| format!("{} ({})", p.name, p.billing()))
            .collect();
        info.account = Some(accounts.join(", ")).filter(|a| !a.is_empty());
    }

    /// How the model it answers with (`default`, else its own choice) is paid. Neither tells a
    /// plan's limits.
    pub fn reading(&self, default: Option<&str>) -> Reading {
        let chosen = default.and_then(|model| model.split_once('/'));
        let own = self.default.as_ref().map(|(provider, _)| provider.as_str());
        let provider = chosen.map(|(provider, _)| provider).or(own);
        Reading {
            billing: match provider.and_then(|id| self.provider(id)) {
                None => Billing::SignedOut,
                Some(provider) if provider.plan => Billing::Subscription,
                Some(_) => Billing::PayPerUse,
            },
            full: true,
            ..Reading::default()
        }
    }
}

/// An error of the provider `provider`'s, or of `agent`'s own, in words the user can act on, with
/// its own after them.
pub fn in_words(agent: &str, provider: &str, error: &str) -> String {
    let lower = error.to_lowercase();
    let says = |words: &[&str]| words.iter().any(|word| lower.contains(word));
    let code = |code: &str| {
        lower
            .split(|c: char| !c.is_ascii_alphanumeric())
            .any(|word| word == code)
    };
    if says(&["no model selected", "no models a", "no api key"]) {
        format!("{} ({error})", signed_out(agent))
    } else if code("401")
        || code("403")
        || says(&["unauthorized", "invalid api key", "authentication required"])
    {
        format!("{provider} refused {agent}'s sign-in: sign in again in the settings ({error})")
    } else if says(&["failed to install"]) {
        format!(
            "{agent} has nothing built in for this model of {provider}'s, and skyarch doesn't let \
             it download programs ({error})"
        )
    } else if code("402") || says(&["insufficient", "credit balance"]) {
        format!("{provider} says there is no credit left ({error})")
    } else if code("429") || says(&["rate limit", "usage limit", "quota"]) {
        format!("{provider} refused the request: a limit is reached ({error})")
    } else if error.is_empty() {
        format!("{agent} failed and gave no reason")
    } else {
        format!("{agent}: {error}")
    }
}

/// The error when no provider is signed in to.
pub fn signed_out(agent: &str) -> String {
    format!("{agent} isn't signed in to any provider: sign in in the settings")
}

/// The error when Anthropic is signed in to with a plan.
pub fn no_plan(agent: &str) -> String {
    format!(
        "{agent} is signed in to Anthropic with a Claude plan, which Anthropic allows only in its \
         own programs: sign in there with an API key, or use Claude Code"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn an_offer(anthropic: bool) -> Offer {
        let model = |provider: &str, id: &str| Offered {
            provider: provider.into(),
            id: id.into(),
            name: id.to_uppercase(),
            efforts: vec!["low".into()],
            pictures: None,
        };
        let provider = |id: &str, name: &str, plan: bool, allowed: bool| SignedInTo {
            id: id.into(),
            name: name.into(),
            plan,
            allowed,
        };
        Offer {
            models: vec![model("openai", "gpt"), model("anthropic", "opus")],
            default: Some(("openai".into(), "gpt".into())),
            providers: vec![
                provider("anthropic", "Anthropic", false, anthropic),
                provider("openai", "OpenAI", true, true),
            ],
            ..Offer::default()
        }
    }

    #[test]
    fn it_offers_the_models_of_the_providers_signed_in_to() {
        let mut info = Info::default();
        an_offer(true).tell(&mut info);
        assert_eq!((info.signed_in, &info.note), (Some(true), &None));
        let gpt = &info.models[0];
        assert_eq!((gpt.id.as_str(), gpt.default), ("openai/gpt", true));
        assert_eq!(gpt.name, "GPT · OpenAI");
        assert_eq!(gpt.description, "OpenAI, your plan");
        assert_eq!(gpt.efforts, ["low"]);
        assert_eq!(info.models[1].description, "Anthropic, paid by use");
        assert_eq!(info.providers.len(), 1);
        assert_eq!(info.providers[0].id, "anthropic");
        assert_eq!(
            info.account.as_deref(),
            Some("Anthropic (paid by use), OpenAI (your plan)")
        );
        // Nothing of one that may not be used.
        let mut info = Info {
            name: "Pi".into(),
            ..Info::default()
        };
        an_offer(false).tell(&mut info);
        assert_eq!(
            (info.models.len(), info.models[0].name.as_str()),
            (1, "GPT")
        );
        assert_eq!(info.note, Some(no_plan("Pi")));
        let mut info = Info::default();
        Offer::default().tell(&mut info);
        assert_eq!((info.signed_in, &info.account), (Some(false), &None));
        // Signed in, but nothing of it can be used: not the same as signed out.
        let offer = Offer {
            note: Some("Sign out of that.".into()),
            ..Offer::default()
        };
        offer.tell(&mut info);
        assert_eq!(info.signed_in, Some(true));
        assert_eq!(info.note.as_deref(), Some("Sign out of that."));
    }

    #[test]
    fn how_it_is_paid_is_its_models_providers() {
        let billing = |model: Option<&str>| an_offer(true).reading(model).billing;
        assert_eq!(billing(None), Billing::Subscription);
        assert_eq!(billing(Some("anthropic/opus")), Billing::PayPerUse);
        assert_eq!(billing(Some("groq/x")), Billing::SignedOut);
    }

    #[test]
    fn errors_say_what_to_do() {
        let why = in_words("Pi", "OpenAI", "401: {\"error\":\"bad key\"}");
        assert!(why.starts_with("OpenAI refused Pi's sign-in"), "{why}");
        assert!(in_words("Pi", "Groq", "HTTP 429").contains("a limit is reached"));
        let why = in_words("OpenCode", "Cohere", "Failed to install x: request failed");
        assert!(why.contains("doesn't let it download programs"), "{why}");
        let why = in_words("OpenCode", "", "No models are available");
        assert!(why.starts_with(&signed_out("OpenCode")), "{why}");
        assert_eq!(in_words("Pi", "x", "boom 4010"), "Pi: boom 4010");
    }
}
