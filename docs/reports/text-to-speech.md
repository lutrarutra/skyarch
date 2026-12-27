# Text to speech: which engine and voices

2026-12-22. What skyarch speaks its answers with. It had to run on the computer it is on, from Rust, on a
processor that a local model may be busy with, and be free to pass on: our code is MIT.

**Chosen: Phonon 31M** by Gradium, through their `ptts` crate, with four voices from their catalogue.
It is quick, starts after a few hundredths of a second, needs no phonemizer and is licensed freely. It
speaks English only.

## Compared

Licences were read at the source: the repository or the model's page. Figures marked *published* are
others', on other machines.

| | Licence: code / model | Turns text to sounds with | Languages | Size | Speed on a processor | Why, or why not |
|---|---|---|---|---|---|---|
| **Phonon 31M** (`ptts` 0.10) | MIT or Apache-2.0 / Apache-2.0 | nothing extra | English | 103 MB, and 0.3 MB a voice | first sound after 20 to 130 ms, 6 to 9 times real time (measured here, two threads) | chosen |
| Phonon 40M, one per language | the same / CC BY-NC 4.0 | nothing extra | 14 and more | 75 MB each | as above | not for commercial use, so not for a distribution |
| Pocket TTS (Kyutai) | MIT / CC BY 4.0 | nothing extra | English, French, German, Portuguese, Italian, Spanish, Dutch | 219 MB a language | about 0.2 s and 6 times real time on a MacBook Air M4 (*published*); 1.4 times real time in another test (*published*) | the second engine, if other languages matter: the `ptts` crate runs it too |
| Kokoro 82M | Apache-2.0 / Apache-2.0 | `misaki`, with espeak-ng (GPL-3.0) for words it doesn't know | 8 | 327 MB, smaller when quantized | 1.5 times real time (*published*), and a whole sentence before its first sound | slow to start, and the GPL part |
| Piper | GPL-3.0 / differs by voice | espeak-ng (GPL-3.0) | 58 | 20 to 136 MB a voice | not measured | the licence |
| Kitten TTS (mini) | Apache-2.0 / Apache-2.0 | `misaki` and `phonemizer`, with espeak-ng (GPL-3.0) | English (0.8) | 81 MB | not measured | the GPL part, and it is Python |
| Supertonic 3 | MIT / OpenRAIL-M | nothing extra | 31 | not looked at | 4 to 8 times real time (*published*) | the model's licence limits what it may be used for |

The `pocket-tts` crate, another way to run Pocket TTS, links Intel's MKL.

How they sound was judged from the engines' own samples and published comparisons, not in a listening test.
Kokoro is usually put level with or above Pocket TTS; Phonon's makers put it first in their own comparison.

## Measured

Ryzen 5 5600 (6 cores, 12 threads), about half of it busy with other builds. There is no figure for an idle
computer yet.

| | First sound after | Times real time | Processor time |
|---|---|---|---|
| Phonon as it comes, a thread for every processor | 115 to 400 ms | 1.5 to 3.7 | 29 to 43 s for 39 s of speech |
| **Two threads** (what skyarch uses), 2 s answer | 84 ms, then 20 ms | 6.2 to 8.9 | |
| Two threads, 18 s answer | 26 to 29 ms | 7.9 to 9.2 | 11 s for 39 s of speech |

- On an M1 Pro (MacBook Pro of 2021), two threads, two builds beside it: first sound after 50 to 75 ms for the first
  answer, then 16 to 60 ms, and 10 to 15 times real time. Loading takes 0.02 to 0.03 s.
- On the Ryzen, loading takes 0.13 s, and 0.3 to 0.4 GB of memory while it is loaded. It is let go after five minutes.
- In the daemon, from an answer being there to its first sound: 0.15 to 0.21 s.
- On a computer that is busy, more threads make it slower: they wait for each other.
- The version with 8-bit weights is much slower here than the full one.

## The voices, and what isn't known about them

*2026-12-27: Gradium now answers this at [gradium.ai/phonon](https://gradium.ai/phonon): "Every catalog voice was made with Voice Design. None is a
recording of a real person."*

| Voice | |
|---|---|
| Harper | US English, female (the first one offered) |
| Miles | US English, male |
| Maeve | British English, female |
| Hugh | British English, male |

They come from `gradium/phonon-voices`, which is Apache-2.0. **Its publisher doesn't say whose recordings the
voices were made from, nor what those people agreed to**; only twelve "character" voices, none of these, are
said to be synthetic. The licence lets us use and pass them on, and nothing suggests a problem, but this is a
gap that only Gradium can close. Until then skyarch downloads them from there, and ships none itself.

The crates that `ptts` brings along are all under licences that ask for no more than being named (MIT,
Apache-2.0, BSD, ISC, Zlib, Unicode-3.0, Unlicense).

## Telling a person from its own voice

For "stop" to work while skyarch speaks, the microphone has to be open then, and hears skyarch too. **That isn't sure
enough yet, so the microphone is shut while it speaks**, and the talk key and Stop end an answer. Listening
meanwhile can be turned on (`interrupt`).

**Tried first: PipeWire's echo cancelling** (WebRTC's). It follows the room bit by bit, as calls need it. Three things
spoke against it here:

- It swallows much of a short word said at the same time: whisper made "stop" of about half of them, and "so", "go"
  or "up" of the others.
- Its own words get through for a moment whenever the sound stumbles. skyarch cut itself off in 2 of 28 answers, and
  paused in about half of the undisturbed ones.
- The module can crash as it is unloaded (pipewire-pulse 1.4.2 did, once in some forty times), so it needed a process
  of its own.

**Now, if it is turned on: skyarch works the echo out itself.** It records what the output plays beside the microphone,
and finds the echo that explains most of the last 0.3 s at once, by least squares. What is left is somebody else, or
nothing. A look takes about 5.5 ms, ten times a second while it speaks. Music on the same output is taken out as well.

What goes wrong is that one of the two recordings loses a few milliseconds (5.3 ms at a time here, one round of
PipeWire's). No single echo explains the sound before and after that. A second look allows for it, with the echo that
the room had before, once that is known.

**Measured** in simulated rooms: PipeWire's loopback from the output to the microphone, with a reverb of 0.35 s and
without. The release build, without debug output, on a computer partly busy with other work. "By itself" is an answer
that nobody disturbed, and that ended or paused.

| | Answers | By itself |
|---|---|---|
| The one answer and voice it was tuned with | 54 | 0 |
| Ten other answers, four voices | 80 | 9 |
| The same, with the second look (what is there now) | 80 | **2** |
| Six of them, with six more of 12 processors kept busy | 12 | 2 |

The bar for having it on by default was fewer than 1 in 50. Both of the two came in the first seconds, when the room
isn't known yet. The first line shows how little a single answer says about it.

How loud somebody has to be, at the microphone and next to skyarch's own voice there (the loudest 0.3 s of each):

| | Ended the answer |
|---|---|
| half as loud, or a third ("stop") | 20 of 20 |
| a quarter ("stop") | 9 of 10 |
| a sixth ("stop") | 7 of 10 |
| an eighth ("stop", before the second look) | 0 of 3 |

It took about 2 s from the beginning of the word to the end of the answer.

**Not tried: a real room, loudspeaker or microphone.** There the sound may stumble less than in this setup, whose
PipeWire ran without real-time priority. But a laptop's loudspeaker is close to its microphone and may be much
louder there than a person, and it distorts, which no echo explains.

## Open

- Do languages other than English matter? Then Pocket TTS comes in beside Phonon, at about 220 MB a language.
- Where do the recordings behind the voices come from?
