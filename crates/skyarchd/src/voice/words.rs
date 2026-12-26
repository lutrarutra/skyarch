//! Words that aren't a request: "stop", and an answer to an approval, which is never given by voice.

/// Whole utterances that stop the agent, by the language they are said in. The first list is for
/// what is said with the key held, too, or without it; the second only with it: words that people say
/// among themselves all the time ("halt" in German, "para" in Spanish), or that mean another thing as
/// often.
const STOP: &[(&str, &[&str], &[&str])] = &[
    (
        "en",
        &[
            "stop",
            "stop it",
            "stop that",
            "stop now",
            "stop this",
            "stop everything",
            "stop the agent",
            "stop talking",
        ],
        &["cancel", "cancel that", "cancel it", "halt", "abort"],
    ),
    (
        "de",
        &["stop", "stopp", "hör auf", "aufhören"],
        &["halt", "anhalten", "abbrechen"],
    ),
    ("nl", &["stop", "hou op"], &["stoppen", "annuleren"]),
    ("sv", &["stopp", "stop", "sluta"], &["avbryt"]),
    ("no", &["stopp", "stop"], &["avbryt", "slutt"]),
    ("da", &["stop", "hold op"], &["afbryd"]),
    ("fi", &["stop", "seis", "lopeta"], &["peruuta", "keskeytä"]),
    (
        "fr",
        &["stop", "arrête", "arrêtez", "arrête-toi", "arrête ça"],
        &["annule"],
    ),
    (
        "it",
        &["stop", "fermati", "fermo"],
        &["ferma", "basta", "annulla"],
    ),
    (
        "es",
        &["stop", "detente"],
        &["para", "basta", "cancela", "alto"],
    ),
    (
        "pt",
        &["stop", "pare agora"],
        &["pare", "para", "cancela", "chega"],
    ),
    ("pl", &["stop", "przestań"], &["anuluj"]),
    ("cs", &["stop", "zastav", "přestaň"], &["zrušit"]),
];

/// In a language of which nothing is known here.
const ANYWHERE: &[&str] = &["stop"];

/// Words beside "stop" that change nothing.
const AROUND: &[&str] = &[
    "please",
    "hey",
    "ok",
    "okay",
    "no",
    "now",
    "skyarch",
    "bitte",
    "por",
    "favor",
    "s'il",
    "te",
    "vous",
    "plaît",
    "s'il-te-plaît",
    "s'il-vous-plaît",
];

/// Words that answer an approval.
const ANSWERS: &[&str] = &[
    "yes",
    "yeah",
    "yep",
    "yup",
    "no",
    "nope",
    "ok",
    "okay",
    "sure",
    "approve",
    "approved",
    "approves",
    "allow",
    "allowed",
    "permit",
    "deny",
    "denied",
    "decline",
    "reject",
    "refuse",
    "confirm",
    "confirmed",
    "accept",
    "accepted",
    "agree",
    "agreed",
    "granted",
    "ja",
    "jawohl",
    "nein",
    "erlauben",
    "genehmigen",
    "genehmigt",
    "bestätigen",
    "ablehnen",
    "oui",
    "non",
    "approuve",
    "accepte",
    "refuse",
    "sí",
    "si",
    "apruebo",
    "acepto",
    "sim",
    "não",
    "aprovo",
    "aceito",
    "confermo",
    "nee",
    "nej",
    "nei",
    "kyllä",
    "joo",
    "ei",
    "tak",
    "nie",
    "ano",
    "ne",
];

/// Words that an answer may have around it, and that say nothing without one.
const WITH_ANSWERS: &[&str] = &[
    "i",
    "i'd",
    "i'll",
    "we",
    "you",
    "it",
    "that",
    "this",
    "the",
    "a",
    "an",
    "to",
    "and",
    "of",
    "so",
    "is",
    "it's",
    "that's",
    "all",
    "can",
    "may",
    "do",
    "don't",
    "go",
    "ahead",
    "please",
    "thanks",
    "thank",
    "for",
    "just",
    "once",
    "run",
    "action",
    "actions",
    "approval",
    "command",
    "commands",
    "request",
    "one",
    "first",
    "both",
    "them",
    "now",
    "fine",
    "right",
    "good",
    "skyarch",
    "hey",
    "das",
    "es",
    "ist",
    "gut",
    "ich",
    "bitte",
    "danke",
    "mach",
    "le",
    "la",
    "l'action",
    "j'approuve",
    "ça",
    "va",
    "bien",
    "merci",
    "por",
    "favor",
    "lo",
    "el",
    "gracias",
];

/// Whole utterances of those words that are an answer as well.
const GO_ON: &[&str] = &[
    "go ahead",
    "do it",
    "please do",
    "please do it",
    "go ahead and do it",
];

/// What whisper writes for sounds that are no words, in brackets or between asterisks: "[BLANK_AUDIO]",
/// "(upbeat music)", "*coughs*".
const SOUNDS: &[&str] = &[
    "applause",
    "audio",
    "barking",
    "beep",
    "beeping",
    "beeps",
    "bell",
    "blank",
    "breath",
    "breathing",
    "buzzing",
    "cheering",
    "chirping",
    "clapping",
    "claps",
    "clears",
    "click",
    "clicking",
    "clicks",
    "cough",
    "coughing",
    "coughs",
    "crying",
    "footsteps",
    "gasps",
    "groans",
    "hum",
    "humming",
    "inaudible",
    "indistinct",
    "keyboard",
    "knocking",
    "laugh",
    "laughing",
    "laughs",
    "laughter",
    "mumbling",
    "music",
    "musik",
    "musique",
    "música",
    "musica",
    "noise",
    "noises",
    "phone",
    "ringing",
    "rustling",
    "screaming",
    "sigh",
    "sighing",
    "sighs",
    "silence",
    "silencio",
    "singing",
    "sneeze",
    "sneezes",
    "sniffing",
    "sniffs",
    "snoring",
    "sound",
    "sounds",
    "speaking",
    "static",
    "stille",
    "throat",
    "thud",
    "ticking",
    "typing",
    "unintelligible",
    "whispering",
    "whistling",
    "wind",
    "yawns",
    "applaus",
    "gelächter",
    "lachen",
    "husten",
    "räuspern",
    "rires",
    "applaudissements",
    "risas",
    "aplausos",
    "risos",
    "risate",
    "applausi",
];

/// Words beside those in such a note.
const OF_SOUNDS: &[&str] = &[
    "a",
    "background",
    "chatter",
    "crowd",
    "dog",
    "door",
    "dramatic",
    "foreign",
    "gentle",
    "heavy",
    "in",
    "language",
    "loud",
    "of",
    "people",
    "piano",
    "playing",
    "plays",
    "quiet",
    "soft",
    "the",
    "upbeat",
];

/// What whisper wrote, without its notes of sounds that are no words; empty if no word is left. Any
/// other brackets and asterisks are the person's: "2 * 3 * 4", "Open (the big one".
pub fn clean(text: &str) -> String {
    let text = text.replace(['♪', '♫'], " ");
    let mut said = String::new();
    let mut rest = text.as_str();
    while let Some(at) = rest.find(['[', '(', '*']) {
        let (before, note) = rest.split_at(at);
        said.push_str(before);
        let end = match note.as_bytes()[0] {
            b'[' => ']',
            b'(' => ')',
            _ => '*',
        };
        match note[1..].split_once(end) {
            Some((inside, after)) if is_sound(inside) => {
                said.push(' ');
                rest = after;
            }
            _ => {
                said.push_str(&note[..1]);
                rest = &note[1..];
            }
        }
    }
    said.push_str(rest);
    if said.chars().any(char::is_alphanumeric) {
        said.split_whitespace().collect::<Vec<_>>().join(" ")
    } else {
        String::new()
    }
}

/// What whisper makes of a noise when it is sure that something was said.
const NOISE: &[&str] = &["you", "thank you", "thanks for watching", "bye", "the end"];

/// Whether `text`, as [`clean`] leaves it, is more than what whisper makes of a noise.
pub fn says_something(text: &str) -> bool {
    let said = plain(text).join(" ");
    !said.is_empty() && !NOISE.contains(&said.as_str())
}

/// Whether `heard` is a part of what is being `said`, which wasn't told from a person's. The words at
/// its ends may be cut off. A single short word may be anybody's: "so" is what is left of many a "stop".
pub fn repeats(heard: &str, said: &str) -> bool {
    let (heard, said) = (plain(heard), plain(said));
    let long = heard.len() > 1 || heard.first().is_some_and(|w| w.chars().count() > 3);
    let last = heard.len().saturating_sub(1);
    let same = |part: &[String]| {
        let mut pairs = part.iter().zip(&heard).enumerate();
        pairs.all(|(i, (whole, word))| {
            let cut = (i == 0 && whole.ends_with(word.as_str()))
                || (i == last && whole.starts_with(word.as_str()));
            cut || whole == word
        })
    };
    long && said.windows(heard.len()).any(same)
}

/// Whether the "stop" that was `heard` may be a word of what is being `said`, or the beginning of one.
pub fn own_stop(heard: &str, said: &str) -> bool {
    let said = plain(said);
    let mut heard = plain(heard).into_iter();
    heard.any(|h| !AROUND.contains(&h.as_str()) && said.iter().any(|w| w.starts_with(&h)))
}

/// Whether `note` names a sound, and nothing else.
fn is_sound(note: &str) -> bool {
    let words = plain(&note.replace('_', " "));
    let known =
        |word: &String| SOUNDS.contains(&word.as_str()) || OF_SOUNDS.contains(&word.as_str());
    words.iter().all(known) && words.iter().any(|w| SOUNDS.contains(&w.as_str()))
}

/// `text` in small letters, without the punctuation whisper adds. "Non-stop" is one word.
fn plain(text: &str) -> Vec<String> {
    text.to_lowercase()
        .replace('’', "'")
        .split(|c: char| !(c.is_alphanumeric() || matches!(c, '\'' | '-')))
        .map(|word| word.trim_matches('-'))
        .filter(|word| !word.is_empty())
        .map(str::to_owned)
        .collect()
}

/// Whether all of `text`, said in `language` with the key held, says to stop: "Stop!", "please stop",
/// "stop, stop, stop". A sentence with the word in it ("stop the music at ten") doesn't.
pub fn is_stop(text: &str, language: &str) -> bool {
    stops(text, language, true)
}

/// Whether "stop" is said in `text`, on its own or as a sentence among others: "… the weather. Stop!
/// Tomorrow …". For what is heard without the key, which may be anybody's: only words that hardly mean
/// anything else, as a sentence of their own. The sentence that `cut` goes through is only a part of
/// one, and whisper ends it all the same: "we have to make this | stop. Then we go". It counts only
/// if nothing but stops is there.
pub fn says_stop(text: &str, language: &str, cut: Cut) -> bool {
    let sentences: Vec<&str> = text
        .split(['.', '!', '?', '…'])
        .filter(|s| s.chars().any(char::is_alphanumeric))
        .collect();
    let first = usize::from(cut.start);
    let last = sentences.len().saturating_sub(usize::from(cut.end));
    stops(text, language, false)
        || sentences
            .get(first..last)
            .unwrap_or_default()
            .iter()
            .any(|sentence| stops(sentence, language, false))
}

/// Where a sound was cut out of speech that goes on beyond it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Cut {
    pub start: bool,
    pub end: bool,
}

/// Whether `text` is made of phrases that say to stop, one after another ("Stop, stop it!"), and of
/// nothing else. The last may be cut short, but not the only one: whisper writes a short word many
/// times over now and then, up to where it is cut.
fn stops(text: &str, language: &str, with_key: bool) -> bool {
    let words = plain(text);
    let bare = |words: &mut dyn Iterator<Item = &'_ str>| -> Vec<String> {
        words
            .filter(|w| !AROUND.contains(w))
            .map(str::to_owned)
            .collect()
    };
    let said = bare(&mut words.iter().map(String::as_str));
    let (always, key) = STOP
        .iter()
        .find(|(code, ..)| *code == language)
        .map_or((ANYWHERE, ANYWHERE), |(_, always, key)| (*always, *key));
    let key = if with_key { key } else { &[] };
    let phrases: Vec<Vec<String>> = always
        .iter()
        .chain(key)
        .map(|phrase| bare(&mut phrase.split(' ')))
        .collect();
    // Whether all of the first so many words are whole phrases.
    let mut whole = vec![false; said.len() + 1];
    whole[0] = true;
    for at in 0..said.len() {
        if !whole[at] {
            continue;
        }
        let rest = &said[at..];
        for phrase in &phrases {
            if rest.starts_with(phrase) {
                whole[at + phrase.len()] = true;
            } else if at > 0 && phrase.starts_with(rest) {
                return true;
            }
        }
    }
    !said.is_empty() && whole[said.len()]
}

/// Whether all of `text` could answer an approval: "Yes.", "Yes, approve it", "No, don't do that".
pub fn is_answer(text: &str) -> bool {
    let words = plain(text);
    let answers = |word: &String| ANSWERS.contains(&word.as_str());
    let around = |word: &String| WITH_ANSWERS.contains(&word.as_str());
    GO_ON.contains(&words.join(" ").as_str())
        || words.iter().any(answers) && words.iter().all(|w| answers(w) || around(w))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stop_is_a_whole_utterance() {
        for (language, text) in [
            ("en", "Stop."),
            ("en", " STOP! "),
            ("en", "Stop, stop, stop!"),
            ("en", "Please stop."),
            ("en", "Okay, stop it now, please."),
            ("en", "Hey skyarch, stop."),
            ("en", "Cancel that."),
            ("en", "Stop! Stop it!"),
            ("en", "Stop. Please stop it now."),
            ("en", "Cancel, stop, stop the"),
            ("de", "Stopp, halt, hör auf!"),
            ("de", "Hör auf!"),
            ("de", "Halt!"),
            ("fr", "Arrête, s’il te plaît."),
            ("fr", "Arrête-toi !"),
            ("es", "Para, por favor."),
            // One nothing is known of here.
            ("tr", "Stop!"),
        ] {
            assert!(is_stop(text, language), "{text}");
        }
        for (language, text) in [
            ("en", ""),
            ("en", "Please."),
            ("en", "Stop the music at ten."),
            ("en", "Don't stop."),
            ("en", "Stop it, stop the music."),
            ("en", "Hör"),
            ("de", "Hör"),
            ("en", "How do I stop a service?"),
            ("en", "Go to the bus stop."),
            ("en", "Unstoppable."),
            ("en", "Non-stop."),
            // Of another language than the one spoken.
            ("en", "Para."),
            ("es", "Cancel."),
        ] {
            assert!(!is_stop(text, language), "{text}");
        }
    }

    #[test]
    fn stop_among_other_sentences() {
        for (language, text) in [
            ("en", "It will rain. Stop! Tomorrow the sun"),
            ("en", "Stop, stop!"),
            ("en", "No, stop."),
            ("en", "Stop, stop it!"),
            ("en", "Stop, stop that."),
            ("en", "Stop, stop talking."),
            ("de", "Stopp, hör auf!"),
            ("fr", "Arrête, arrête ça !"),
            // As whisper hears one short word.
            (
                "en",
                "stop stop stop stop stop stop stop stop stop stop stop stop",
            ),
            (
                "en",
                "Stop it, please, stop it, please, stop it, please, stop",
            ),
            ("de", "Was macht es denn da? Stopp!"),
        ] {
            assert!(says_stop(text, language, Cut::default()), "{text}");
        }
        for (language, text) in [
            ("en", "The next stop is the station."),
            ("en", "Yes. Approve it. Open Firefox."),
            ("de", "Das war gut, halt, wie immer."),
            ("de", "Halt."),
            ("en", "no, cancel, I meant Tuesday"),
            ("en", "Cancel."),
            ("es", "Say yes, no, para, basta."),
            ("en", "Say yes, no, para, basta."),
            ("es", "Para."),
            ("pt", "Pare."),
            ("en", "non-stop"),
            ("en", ""),
            ("en", "They stop, they stop, they stop"),
            ("en", "They stop, they stop"),
            ("en", "Stop it, stop the music"),
            // With the key only.
            ("en", "Stop, cancel."),
            ("en", "It goes on non-stop. No-stop."),
        ] {
            assert!(!says_stop(text, language, Cut::default()), "{text}");
        }
    }

    #[test]
    fn a_sentence_that_was_cut_is_no_stop() {
        let [start, end] = [(true, false), (false, true)].map(|(start, end)| Cut { start, end });
        let both = Cut {
            start: true,
            end: true,
        };
        // "We have to make this stop. Then we go to", and "Stop the music", through a window.
        for cut in [start, both] {
            assert!(!says_stop("stop. Then we go to", "en", cut));
        }
        for cut in [end, both] {
            assert!(!says_stop("It is late. Stop.", "en", cut));
        }
        assert!(says_stop("Stop! Then we go to", "en", end));
        assert!(says_stop("It is late. Stop!", "en", start));
        for cut in [start, end, both] {
            assert!(says_stop("It is late. Stop! Then we", "en", cut));
            assert!(says_stop("Stop, stop it!", "en", cut) && says_stop("Stop.", "en", cut));
            assert!(!says_stop("", "en", cut) && !says_stop("Late.", "en", cut));
        }
    }

    #[test]
    fn an_answer_is_a_whole_utterance() {
        for text in [
            "Yes.",
            "Go ahead!",
            "Sí.",
            "Yes, approve it.",
            "Yes. Approve it.",
            "Approve the command, please.",
            "No, don't do that.",
            "Okay, I approve.",
            "Ja, bitte.",
            // What a command's approval offers beside it.
            "Allow for this request.",
            "Allow it for this request, please.",
            "Yes, run it.",
            "Allow the commands just this once.",
        ] {
            assert!(is_answer(text), "{text}");
        }
        for text in [
            "",
            "Yes, open the door.",
            "Open Firefox.",
            "Do this first.",
            "Run it for this one.",
            "Approve the invoice from Tuesday.",
        ] {
            assert!(!is_answer(text), "{text}");
        }
    }

    #[test]
    fn a_noise_says_nothing_and_an_echo_repeats() {
        assert!(says_something("So."));
        assert!(!says_something("Thank you."));
        assert!(!says_something(&clean("[BLANK_AUDIO]")));
        let own = "I found three letters, from the bank.";
        assert!(repeats("Letters from", own));
        assert!(repeats("ound three let", own) && repeats("letters", own));
        assert!(!repeats("the", own) && !repeats("start", own) && !repeats("", own));
        assert!(!repeats("found letters", own));
        assert!(own_stop("Stop!", "The bus stop is here.") && own_stop("stop", "It stopped."));
        assert!(!own_stop("Please stop.", "Please wait.") && !own_stop("Stop.", own));
    }

    #[test]
    fn only_notes_of_sounds_are_taken_out() {
        for (written, said) in [
            (" [BLANK_AUDIO]", ""),
            ("(upbeat music) Open the door.", "Open the door."),
            ("*coughs* Hello *laughs*", "Hello"),
            ("[ Silence ]", ""),
            ("(speaking in foreign language)", ""),
            ("♪ ♪", ""),
            (" . ", ""),
            // What the person said.
            ("Open (the big one", "Open (the big one"),
            ("Open (the big one) now", "Open (the big one) now"),
            ("What is 2 * 3 * 4?", "What is 2 * 3 * 4?"),
            (
                "Play (music for airports) (music)",
                "Play (music for airports)",
            ),
            ("Call f(x) and a[0]", "Call f(x) and a[0]"),
            ("Open () and (", "Open () and ("),
        ] {
            assert_eq!(clean(written), said, "{written}");
        }
    }
}
