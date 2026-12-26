//! What this computer is, from where the kernel, the firmware and the distribution say it. Each is
//! empty where nobody does.

use std::fs;

fn read(path: &str) -> String {
    fs::read_to_string(path)
        .unwrap_or_default()
        .trim_matches(['\0', '\n', ' '])
        .to_owned()
}

/// The distribution.
pub fn system() -> String {
    field(&read("/etc/os-release"), "PRETTY_NAME", '=')
}

pub fn kernel() -> String {
    read("/proc/sys/kernel/osrelease")
}

/// The computer's name on the network.
pub fn name() -> String {
    read("/proc/sys/kernel/hostname")
}

/// The maker and the model.
pub fn model() -> String {
    model_from(read)
}

fn model_from(read: impl Fn(&str) -> String) -> String {
    let maker = read("/sys/class/dmi/id/sys_vendor");
    let product = read("/sys/class/dmi/id/product_name");
    if product.is_empty() {
        // ARM.
        return read("/proc/device-tree/model");
    }
    match product.starts_with(&maker) {
        true => product,
        false => format!("{maker} {product}"),
    }
}

/// Whether it is a Mac with Apple's own processor: only those have a device tree that says so.
pub fn is_mac() -> bool {
    is_mac_from(&read("/proc/device-tree/compatible"))
}

/// The kinds of board that this one is, each ended by a NUL.
fn is_mac_from(compatible: &str) -> bool {
    compatible
        .split('\0')
        .any(|kind| kind.starts_with("apple,"))
}

/// Empty on ARM, where the kernel knows only the cores' numbers.
pub fn processor() -> String {
    field(&read("/proc/cpuinfo"), "model name", ':')
}

pub fn memory() -> String {
    memory_from(&read("/proc/meminfo"))
}

fn memory_from(meminfo: &str) -> String {
    let total = field(meminfo, "MemTotal", ':');
    match total.trim_end_matches("kB").trim().parse::<u64>() {
        Ok(kib) => gibibytes(kib * 1024),
        Err(_) => String::new(),
    }
}

/// How much of the system's disk is free.
pub fn disk() -> String {
    match rustix::fs::statvfs("/") {
        Ok(disk) => format!(
            "{} free of {}",
            // What anyone may still write, without root's reserve.
            gibibytes(disk.f_bavail * disk.f_frsize),
            gibibytes(disk.f_blocks * disk.f_frsize)
        ),
        Err(_) => String::new(),
    }
}

fn gibibytes(bytes: u64) -> String {
    let gibibytes = bytes as f64 / f64::from(1 << 30);
    match gibibytes {
        100.0.. => format!("{gibibytes:.0} GiB"),
        _ => format!("{gibibytes:.1} GiB"),
    }
}

/// The first value of `name` in lines of `name SEPARATOR value`, without quotes.
fn field(text: &str, name: &str, separator: char) -> String {
    text.lines()
        .filter_map(|line| line.split_once(separator))
        .find(|(key, _)| key.trim() == name)
        .map(|(_, value)| value.trim().trim_matches('"').to_owned())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_the_files_say() {
        let release = "NAME=\"Arch Linux\"\nPRETTY_NAME=\"Arch Linux\"\n";
        assert_eq!(field(release, "PRETTY_NAME", '='), "Arch Linux");
        assert_eq!(field(release, "VERSION", '='), "");
        assert_eq!(memory_from("MemTotal:       16303428 kB\n"), "15.5 GiB");
        assert_eq!(memory_from(""), "");
        assert!(disk().contains(" free of "));
    }

    #[test]
    fn a_maker_is_said_once() {
        let dmi = |product: &'static str| {
            move |path: &str| match path.rsplit('/').next() {
                Some("sys_vendor") => "Framework".to_owned(),
                Some("product_name") => product.to_owned(),
                _ => String::new(),
            }
        };
        assert_eq!(model_from(dmi("Laptop 13")), "Framework Laptop 13");
        assert_eq!(model_from(dmi("Framework 13")), "Framework 13");
        let apple = |path: &str| match path {
            "/proc/device-tree/model" => "Apple MacBook Air (M2)".to_owned(),
            _ => String::new(),
        };
        assert_eq!(model_from(apple), "Apple MacBook Air (M2)");
    }

    #[test]
    fn a_mac_is_known_by_its_board() {
        assert!(is_mac_from("apple,j413\0apple,t8112\0apple,arm-platform"));
        assert!(!is_mac_from("raspberrypi,5-model-b\0brcm,bcm2712"));
        assert!(!is_mac_from(""), "a PC has no device tree");
    }
}
