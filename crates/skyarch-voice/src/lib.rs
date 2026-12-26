//! Hearing and speaking for skyarch: the microphone and the outputs ([`audio`]), where speech begins
//! and ends ([`listen`]), speech to text (`whisper`, behind the feature of that name), text to speech
//! ([`speak`]; `phonon`, behind the feature of that name), how fast it is ([`stretch`]), and what of
//! that comes back through the microphone ([`echo`]). All of it on this computer: no sound leaves it, and none is
//! written anywhere.

pub mod audio;
pub mod echo;
pub mod listen;
#[cfg(feature = "phonon")]
pub mod phonon;
pub mod speak;
pub mod stretch;
#[cfg(feature = "whisper")]
pub mod whisper;

/// Ends the process at once, as `std::process::exit` does, but without what C and C++ libraries have
/// done at the end. One thing of that is that whisper.cpp takes away tables which it reads as it
/// calculates: a thread that hears just then would crash, and a crash be reported.
#[allow(unsafe_code)]
pub fn exit(code: i32) -> ! {
    unsafe extern "C" {
        /// Of POSIX.
        safe fn _exit(code: std::ffi::c_int) -> !;
    }
    _exit(code)
}

#[cfg(test)]
mod tests {
    use std::process::Command;

    /// What a C++ library does at the end.
    #[allow(unsafe_code)]
    fn at_the_end(call: extern "C" fn()) {
        unsafe extern "C" {
            safe fn atexit(call: extern "C" fn()) -> std::ffi::c_int;
        }
        assert_eq!(atexit(call), 0);
    }

    extern "C" fn says_so() {
        eprintln!("the end");
    }

    #[test]
    #[ignore = "the other process of nothing_is_done_at_the_end"]
    fn ends() {
        at_the_end(says_so);
        match std::env::var("SKYARCH_TEST_END").as_deref() {
            Ok("exit") => super::exit(3),
            Ok(_) => std::process::exit(3),
            Err(_) => {}
        }
    }

    #[test]
    fn nothing_is_done_at_the_end() {
        for (how, done) in [("exit", false), ("std", true)] {
            let ended = Command::new(std::env::current_exe().unwrap())
                .args(["--ignored", "--exact", "--nocapture", "tests::ends"])
                .env("SKYARCH_TEST_END", how)
                .output()
                .unwrap();
            assert_eq!(ended.status.code(), Some(3));
            let said = String::from_utf8_lossy(&ended.stderr).contains("the end");
            assert_eq!(said, done, "{how}");
        }
    }
}
