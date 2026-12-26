//! M0 spike: one search over every software catalog on the machine, and Flatpak through its own
//! library.
//!
//! - **AppStream** (`libappstream`): one pool loads Arch's repository catalog
//!   (`archlinux-appstream-data`), the user's and system's Flatpak remotes' catalogs and the
//!   metadata of installed software; a search runs over all of it at once.
//! - **Flatpak** (`libflatpak`): what is installed per user, and what an install would cost
//!   before it runs.
//!
//! Run on the machine with the catalogs (the dev VM): `cargo run --release -- [query ...]`.

use std::time::{Duration, Instant};

use libappstream::prelude::*;
use libappstream::{BundleKind, Component, ComponentKind, Pool};
use libflatpak::prelude::*;
use libflatpak::{Installation, RefKind, Transaction};

/// Queries, each with (part of) the ID of the app most people would mean.
const QUERIES: &[(&str, &str)] = &[
    ("calculator", "org.gnome.calculator"),
    ("text editor", "org.gnome.texteditor"),
    ("web browser", "org.mozilla.firefox"),
    ("photo editor", "org.gimp.gimp"),
    ("spotify", "com.spotify.client"),
    ("office", "org.libreoffice.libreoffice"),
    ("video player", "org.videolan.vlc"),
    ("terminal", "kitty"),
    ("draw", "org.kde.krita"),
    ("pdf", "papers"),
];

fn main() {
    let queries: Vec<String> = std::env::args().skip(1).collect();
    let queries: Vec<(&str, &str)> = if queries.is_empty() {
        QUERIES.to_vec()
    } else {
        queries.iter().map(|q| (q.as_str(), "")).collect()
    };

    // AppStream: load every catalog, then search.
    let started = Instant::now();
    let pool = Pool::new();
    pool.load(libappstream::gio::Cancellable::NONE)
        .expect("the catalogs load");
    let load = started.elapsed();
    let all = pool.components().map(|b| b.as_array()).unwrap_or_default();
    let apps: Vec<&Component> = all
        .iter()
        .filter(|c| c.kind() == ComponentKind::DesktopApp)
        .collect();
    let flatpak = apps
        .iter()
        .filter(|c| c.bundle(BundleKind::Flatpak).is_some())
        .count();
    let packaged = apps.iter().filter(|c| c.pkgname().is_some()).count();
    println!(
        "AppStream: {} components, {} desktop apps ({} from Flatpak remotes, {} from packages), \
         loaded in {}",
        all.len(),
        apps.len(),
        flatpak,
        packaged,
        ms(load)
    );

    for &(query, meant) in &queries {
        let started = Instant::now();
        let found = pool.search(query).map(|b| b.as_array()).unwrap_or_default();
        let took = started.elapsed();
        let found: Vec<&Component> = found
            .iter()
            .filter(|c| c.kind() == ComponentKind::DesktopApp)
            .collect();
        // The same results with Flathub's verified publishers first, in order otherwise.
        let mut verified_first = found.clone();
        verified_first.sort_by_key(|c| !verified(c));
        let rank_verified = verified_first.iter().position(|c| {
            c.id()
                .is_some_and(|id| !meant.is_empty() && id.to_lowercase().contains(meant))
        });
        let verified_count = found.iter().filter(|c| verified(c)).count();
        let rank = (!meant.is_empty())
            .then(|| {
                found
                    .iter()
                    .position(|c| c.id().is_some_and(|id| id.to_lowercase().contains(meant)))
            })
            .flatten();
        let rank = match (meant.is_empty(), rank) {
            (true, _) => String::new(),
            (false, Some(r)) => format!(", {meant} at {}", r + 1),
            (false, None) => format!(", {meant} not found"),
        };
        let rank_verified = rank_verified
            .map(|r| format!(" ({} with verified first)", r + 1))
            .unwrap_or_default();
        println!(
            "\n{query:?}: {} apps ({verified_count} verified) in {}{rank}{rank_verified}",
            found.len(),
            ms(took)
        );
        for c in found.iter().take(6) {
            println!(
                "  {:<28} {:<44} {}",
                c.name().unwrap_or_default(),
                c.id().unwrap_or_default(),
                source(c)
            );
        }
    }

    // Flatpak: what is installed per user, and what an install would cost.
    println!();
    let started = Instant::now();
    let user =
        Installation::new_user(libflatpak::gio::Cancellable::NONE).expect("the user installation");
    let installed = user
        .list_installed_refs(libflatpak::gio::Cancellable::NONE)
        .expect("the installed refs");
    println!(
        "Flatpak (user): {} refs installed, listed in {}",
        installed.len(),
        ms(started.elapsed())
    );
    for r in &installed {
        println!(
            "  {:<44} {:<8} {:>8} MiB  from {}",
            r.name().unwrap_or_default(),
            r.branch().unwrap_or_default(),
            r.installed_size() / (1 << 20),
            r.origin().unwrap_or_default()
        );
    }
    for app in ["org.gnome.TextEditor", "org.mozilla.firefox"] {
        let started = Instant::now();
        match user.fetch_remote_ref_sync(
            "flathub",
            RefKind::App,
            app,
            None,
            Some("stable"),
            libflatpak::gio::Cancellable::NONE,
        ) {
            Ok(r) => println!(
                "  install {app}: download {} MiB, installed {} MiB (asked Flathub in {})",
                r.download_size() / (1 << 20),
                r.installed_size() / (1 << 20),
                ms(started.elapsed())
            ),
            Err(e) => println!("  install {app}: {e}"),
        }
    }

    // The whole plan of an install, runtimes included, read when the transaction is ready and
    // then refused: nothing is downloaded.
    for app in ["org.gnome.TextEditor", "org.mozilla.firefox"] {
        let started = Instant::now();
        let transaction = Transaction::for_installation(&user, libflatpak::gio::Cancellable::NONE)
            .expect("a transaction");
        transaction
            .add_install("flathub", &format!("app/{app}/x86_64/stable"), &[])
            .expect("the install is added");
        transaction.connect_ready(move |t| {
            let ops = t.operations();
            let download: u64 = ops.iter().map(|o| o.download_size()).sum();
            let installed: u64 = ops.iter().map(|o| o.installed_size()).sum();
            println!(
                "  plan for {app}: {} operations, download {} MiB, installed {} MiB (ready in {})",
                ops.len(),
                download / (1 << 20),
                installed / (1 << 20),
                ms(started.elapsed())
            );
            for o in &ops {
                println!(
                    "    {:?} {} ({} MiB)",
                    o.operation_type(),
                    o.get_ref().unwrap_or_default(),
                    o.download_size() / (1 << 20)
                );
            }
            false
        });
        match transaction.run(libflatpak::gio::Cancellable::NONE) {
            Ok(()) => println!("  {app}: ran (not expected)"),
            Err(e) => println!("  {app}: stopped before downloading ({e})"),
        }
    }
}

/// Whether Flathub has verified the app's publisher.
fn verified(c: &Component) -> bool {
    c.custom_value("flathub::verification::verified")
        .is_some_and(|v| v == "true")
}

/// Where a component comes from: a Flatpak remote, a repository package, or installed metadata.
fn source(c: &Component) -> String {
    let origin = c.origin().unwrap_or_default();
    if let Some(bundle) = c.bundle(BundleKind::Flatpak) {
        format!("flatpak {} ({origin})", bundle.id().unwrap_or_default())
    } else if let Some(pkg) = c.pkgname() {
        format!("package {pkg} ({origin})")
    } else {
        format!("installed ({origin})")
    }
}

fn ms(d: Duration) -> String {
    format!("{} ms", d.as_millis())
}
