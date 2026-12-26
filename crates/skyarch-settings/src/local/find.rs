//! Searching Hugging Face for a model that can run here, and choosing a size of it.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use gtk::prelude::*;
use gtk::{Align, Orientation, glib};
use skyarch_system::agents::{Agents, Quant, Repository};
use skyarch_ui::{self as ui, Row, Size, Variant};

use crate::pieces::{away, persons};

/// Fewer letters find anything.
const LEAST: usize = 2;
/// How long the typing rests before it's searched, in milliseconds: each is asked of Hugging Face.
const REST: u32 = 500;

type Get = Rc<dyn Fn(&str, &str)>;

/// Asks for a model; `get` gets its repository and size, and the dialog closes.
pub(super) fn model(
    parent: &gtk::Window,
    agents: &Arc<dyn Agents>,
    get: impl Fn(&str, &str) + 'static,
) -> ui::Dialog {
    let dialog = persons(ui::Dialog::new(
        parent,
        "Find a model",
        "On Hugging Face, in the GGUF format. A smaller size is quicker and less exact: Q4_K_M is a good \
         start.",
    ));
    let search = ui::search("Search, such as qwen3");
    search.set_search_delay(REST);
    dialog.body().append(&search);
    let results = gtk::Box::new(Orientation::Vertical, 8);
    let scrolled = ui::scrolled(&results);
    scrolled.set_hscrollbar_policy(gtk::PolicyType::Never);
    scrolled.set_min_content_height(320);
    dialog.body().append(&scrolled);
    dialog.add_cancel("Close");
    let shown = dialog.clone();
    let get: Get = Rc::new(move |repository, quant| {
        get(repository, quant);
        shown.close();
    });

    // Which search is the latest: an answer to another comes too late.
    let latest = Rc::new(Cell::new(0_u32));
    let find = {
        let (agents, results) = (agents.clone(), results.clone());
        move |words: &str| {
            let words = words.trim().to_owned();
            let number = latest.get() + 1;
            latest.set(number);
            ui::clear(&results);
            if words.chars().count() < LEAST {
                return;
            }
            results.append(&ui::muted("Searching…"));
            let (agents, results) = (agents.clone(), results.clone());
            let (latest, get) = (latest.clone(), get.clone());
            glib::spawn_future_local(async move {
                let asked = agents.clone();
                let found = away(move || asked.search(&words)).await;
                if latest.get() != number {
                    return;
                }
                ui::clear(&results);
                match found {
                    Some(Ok(found)) if found.is_empty() => {
                        results.append(&ui::muted("No model that can run here matches."));
                    }
                    Some(Ok(found)) => {
                        let list = ui::list();
                        for repository in &found {
                            list.append(&repository_row(repository, &agents, &get));
                        }
                        results.append(&list);
                    }
                    Some(Err(error)) => results.append(&ui::muted(&error.to_string())),
                    None => {}
                }
            });
        }
    };
    let find = Rc::new(find);
    let typed = find.clone();
    search.connect_search_changed(move |search| typed(&search.text()));
    search.connect_activate(move |search| find(&search.text()));
    dialog.present();
    dialog
}

/// A repository; pressed, it opens its sizes.
fn repository_row(repository: &Repository, agents: &Arc<dyn Agents>, get: &Get) -> gtk::Box {
    let item = gtk::Box::new(Orientation::Vertical, 0);
    let open = gtk::Button::new();
    open.add_css_class("ui-row");
    let mut about = format!("{} downloads", count(repository.downloads));
    if repository.vision {
        about.push_str(", sees pictures");
    }
    let line = gtk::Box::new(Orientation::Horizontal, 10);
    let words = ui::texts(&repository.id, &about);
    words.set_hexpand(true);
    line.append(&words);
    let chevron = ui::icon("lucide-chevron-down-symbolic");
    chevron.add_css_class("chevron");
    chevron.set_valign(Align::Center);
    line.append(&chevron);
    open.set_child(Some(&line));
    ui::speak(&open, &repository.id);
    let sizes = gtk::Box::new(Orientation::Vertical, 0);
    sizes.add_css_class("sizes");
    let revealer = ui::opener(&open, &sizes);
    item.append(&open);
    item.append(&revealer);
    let read = Cell::new(false);
    let (agents, get, id) = (agents.clone(), get.clone(), repository.id.clone());
    open.connect_clicked(move |_| {
        // Its files are read the first time it opens.
        if read.replace(true) {
            return;
        }
        let waiting = ui::muted("Listing its sizes…");
        sizes.append(&waiting);
        let (agents, asked) = (agents.clone(), id.clone());
        let (sizes, get, id) = (sizes.clone(), get.clone(), id.clone());
        glib::spawn_future_local(async move {
            let listed = away(move || agents.sizes(&asked)).await;
            ui::clear(&sizes);
            match listed {
                Some(Ok((quants, _))) if quants.is_empty() => {
                    sizes.append(&ui::muted("It has none that can run here."));
                }
                Some(Ok((quants, sees))) => {
                    if let Some(size) = sees {
                        sizes.append(&ui::muted(&format!(
                            "The part that sees pictures comes with it ({}).",
                            glib::format_size(size)
                        )));
                    }
                    for quant in &quants {
                        sizes.append(&size_row(&id, quant, &get));
                    }
                }
                Some(Err(error)) => sizes.append(&ui::muted(&error.to_string())),
                None => {}
            }
        });
    });
    item
}

fn size_row(repository: &str, quant: &Quant, get: &Get) -> gtk::Box {
    let mut about = glib::format_size(quant.size).to_string();
    if quant.files > 1 {
        about.push_str(&format!(" in {} files", quant.files));
    }
    let button = ui::button("Download", Variant::Outline);
    ui::dress(&button, Variant::Outline, Size::Small);
    ui::speak(&button, &format!("Download {repository} {}", quant.name));
    let row = Row::new(&quant.name, &about).with(&button).root().clone();
    let (get, repository, name) = (get.clone(), repository.to_owned(), quant.name.clone());
    button.connect_clicked(move |_| get(&repository, &name));
    row
}

/// `12.3k`, `1.2M`.
fn count(of: u64) -> String {
    match of {
        0..1_000 => of.to_string(),
        1_000..1_000_000 => format!("{:.1}k", of as f64 / 1e3),
        _ => format!("{:.1}M", of as f64 / 1e6),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn large_numbers_are_short() {
        assert_eq!(count(999), "999");
        assert_eq!(count(12_340), "12.3k");
        assert_eq!(count(1_200_000), "1.2M");
    }
}
