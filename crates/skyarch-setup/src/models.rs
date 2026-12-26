//! Which model to suggest for skyarch's own agent: nobody should have to know one to begin.
//!
//! They are the ones measured on skyarch's own tasks (docs/reports/model-timing.md), as their
//! makers publish them for llama-server. Any other can be searched for.

use std::fs;
use std::path::Path;

/// A model to suggest.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Suggestion {
    /// `Qwen/Qwen3-VL-8B-Instruct-GGUF`, on Hugging Face.
    pub repo: &'static str,
    pub quant: &'static str,
    pub name: &'static str,
    pub about: &'static str,
    /// What there is to download, in bytes: the model, and its part for pictures.
    pub files: u64,
    /// What it keeps of a conversation, in bytes, with the window that skyarch-llama.service sets.
    window: u64,
}

/// What a model takes to work in, in bytes, beside its files and the window: 1.6 GB, measured while it read whole
/// screens (docs/reports/apple-silicon.md), and the earlier prompts that skyarch-llama.service lets it keep.
const WORK: u64 = 1_600_000_000 + (512 << 20);

impl Suggestion {
    /// The memory it takes while it runs, in bytes.
    pub fn takes(&self) -> u64 {
        self.files + self.window + WORK
    }
}

/// Whether a model fits a computer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fit {
    Fits,
    /// It runs, with little memory left for other programs, or not all of it on the graphics processor.
    Tight,
    /// It runs, but not all of it on the graphics card, whose memory is too small.
    Slow,
    TooLarge,
}

/// The memory of a computer, in bytes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Memory {
    /// All it has, which its graphics share where they have none of their own (a Mac's).
    pub main: u64,
    /// A graphics card's own.
    pub card: Option<u64>,
}

impl Memory {
    /// This computer's; none where Linux doesn't say.
    pub fn here() -> Option<Memory> {
        let told = fs::read_to_string("/proc/meminfo").ok()?;
        Some(Memory {
            main: total(&told)?,
            // What the driver of a shared one names is only what it has set aside.
            card: video_memory().filter(|memory| *memory >= 2 * GB),
        })
    }

    /// Whether `one` fits, by what it takes while it runs, not by how well it answers.
    pub fn fits(&self, one: &Suggestion) -> Fit {
        let takes = one.takes();
        let left = self.main.saturating_sub(takes);
        match self.card {
            Some(card) if card >= takes => Fit::Fits,
            _ if left < BARE => Fit::TooLarge,
            Some(_) => Fit::Slow,
            // Where the memory is shared, Linux lets the graphics have half of it: Mesa's driver on an M1 Pro, and
            // the kernel for AMD's. What doesn't go in there is left to the processor.
            None if left < ROOM || takes > self.main / 2 => Fit::Tight,
            None => Fit::Fits,
        }
    }

    /// The suggestions, the best for this computer first: the largest that fits, then the others from the
    /// smallest up.
    pub fn suggestions(&self) -> Vec<&'static Suggestion> {
        let mut all: Vec<&Suggestion> = SUGGESTIONS.iter().collect();
        if let Some(best) = all.iter().rposition(|one| self.fits(one) == Fit::Fits) {
            all[..=best].rotate_right(1);
        }
        all
    }
}

/// What the desktop and a browser want beside a model, in bytes.
const ROOM: u64 = 6 * GB;

/// The least with which a desktop still works, in bytes.
const BARE: u64 = 3 * GB;

fn total(meminfo: &str) -> Option<u64> {
    let line = meminfo.lines().find(|line| line.starts_with("MemTotal:"))?;
    let kilobytes: u64 = line.split_whitespace().nth(1)?.parse().ok()?;
    Some(kilobytes * 1024)
}

const GB: u64 = 1_000_000_000;

/// From the smallest up.
pub const SUGGESTIONS: [Suggestion; 3] = [
    Suggestion {
        repo: "ggml-org/Qwen3-VL-2B-Instruct-GGUF",
        quant: "Q8_0",
        name: "Qwen3-VL 2B",
        about: "Quick on most computers; best at short, simple requests.",
        files: 2_279_480_352,
        window: 1_879_048_192,
    },
    Suggestion {
        repo: "Qwen/Qwen3-VL-4B-Instruct-GGUF",
        quant: "Q8_0",
        name: "Qwen3-VL 4B",
        about: "Sees more on the screen.",
        files: 5_116_586_400,
        window: 2_415_919_104,
    },
    Suggestion {
        repo: "Qwen/Qwen3-VL-8B-Instruct-GGUF",
        quant: "Q8_0",
        name: "Qwen3-VL 8B",
        about: "The most reliable of the three.",
        files: 9_868_549_280,
        window: 2_415_919_104,
    },
];

/// The most memory a graphics card of this computer has, in bytes, where its driver says it to
/// everyone: AMD's does.
pub fn video_memory() -> Option<u64> {
    video_memory_in(Path::new("/sys/class/drm"))
}

fn video_memory_in(cards: &Path) -> Option<u64> {
    fs::read_dir(cards)
        .ok()?
        .flatten()
        .filter_map(|card| {
            let total = fs::read_to_string(card.path().join("device/mem_info_vram_total")).ok()?;
            total.trim().parse().ok()
        })
        .max()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_fits_goes_by_the_memory_there_is() {
        let fits = |main, card: Option<u64>| {
            let memory = Memory {
                main: main * GB,
                card: card.map(|card| card * GB),
            };
            SUGGESTIONS.map(|one| memory.fits(&one))
        };
        use Fit::{Fits, Slow, Tight, TooLarge};
        // Shared, as a Mac's.
        assert_eq!(fits(8, None), [TooLarge; 3]);
        assert_eq!(fits(16, None), [Fits, Tight, TooLarge]);
        assert_eq!(fits(24, None), [Fits, Fits, Tight]);
        assert_eq!(fits(32, None), [Fits; 3]);
        // A card of its own.
        assert_eq!(fits(16, Some(17)), [Fits; 3]);
        assert_eq!(fits(16, Some(12)), [Fits, Fits, TooLarge]);
        assert_eq!(fits(32, Some(8)), [Fits, Slow, Slow]);
        assert_eq!(fits(8, Some(4)), [TooLarge; 3]);
        assert_eq!(
            total("MemTotal:       15758540 kB\nMemFree: 1 kB"),
            Some(16_136_744_960)
        );
        assert_eq!(total(""), None);
    }

    #[test]
    fn what_a_model_takes_is_what_was_measured() {
        // On an M1 Pro, 2026-12-25, without earlier prompts: the 2B, and the 4B at Q4_K_M.
        let small = Suggestion {
            files: 2_497_281_664 + 836_180_256,
            ..SUGGESTIONS[1]
        };
        let kept = 512 << 20;
        for (one, measured) in [(SUGGESTIONS[0], 5_800_000_000), (small, 7_350_000_000)] {
            assert!((one.takes() - kept).abs_diff(measured) < GB / 4);
        }
        // What it goes by is what the server is started with.
        let unit = include_str!("../../../config/systemd/skyarch-llama.service");
        assert!(unit.contains("--ctx-size 16384 --parallel 1 --cache-ram 512 "));
    }

    #[test]
    fn the_best_that_fits_comes_first() {
        let names = |main| {
            let memory = Memory {
                main: main * GB,
                card: None,
            };
            let names = memory.suggestions().into_iter().map(|one| one.name);
            names
                .map(|name| name.trim_start_matches("Qwen3-VL "))
                .collect::<Vec<_>>()
        };
        assert_eq!(names(8), ["2B", "4B", "8B"]);
        assert_eq!(names(16), ["2B", "4B", "8B"]);
        assert_eq!(names(24), ["4B", "2B", "8B"]);
        assert_eq!(names(32), ["8B", "2B", "4B"]);
    }

    #[test]
    fn the_cards_memory_is_read_where_its_driver_says() {
        let folder = std::env::temp_dir().join(format!("skyarch-cards-{}", std::process::id()));
        assert_eq!(video_memory_in(&folder), None);
        for (card, total) in [
            ("card0", Some("536870912\n")),
            ("card1", None),
            ("card2", Some("17163091968\n")),
        ] {
            let device = folder.join(card).join("device");
            fs::create_dir_all(&device).unwrap();
            if let Some(total) = total {
                fs::write(device.join("mem_info_vram_total"), total).unwrap();
            }
        }
        assert_eq!(video_memory_in(&folder), Some(17_163_091_968));
        fs::remove_dir_all(&folder).unwrap();
    }
}
