//! Shows the hand in the Hyprland this is started in, until it is stopped.

fn main() {
    let hand = skyarch_hand::Hand::new();
    hand.set_on(true);
    loop {
        std::thread::park();
    }
}
