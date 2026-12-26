//! The effort control: Auto, the model's own effort, is a checkbox; without it a slider goes
//! through the levels the model takes. Shared by a chat's picker and the settings.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{Align, Label, Orientation};

use skyarch_ui::{checkbox, leave_wheel};

thread_local! {
    /// The level last picked, by any of the controls: where the slider starts when Auto goes.
    static LAST: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// The effort of a model that takes `levels` (least first), at `effort` (None: auto). `changed`
/// gets each new effort as the slider settles on a step, or Auto is checked or cleared.
pub fn effort_control(
    levels: &[String],
    effort: Option<&str>,
    changed: impl Fn(Option<String>) + 'static,
) -> gtk::Box {
    let start = LAST.with_borrow(|last| start(levels, effort, last.as_deref()));
    let levels: Rc<[String]> = levels.into();
    let at = Rc::new(Cell::new(start));
    let changed = Rc::new(changed);

    let section = gtk::Box::new(Orientation::Vertical, 4);
    section.add_css_class("effort-control");
    let top = gtk::Box::new(Orientation::Horizontal, 12);
    let title = Label::new(Some("Effort"));
    title.add_css_class("heading");
    title.add_css_class("ui-heading");
    title.set_valign(Align::Center);
    top.append(&title);
    let auto = checkbox("Auto");
    auto.set_tooltip_text(Some("The model's own effort"));
    auto.update_property(&[gtk::accessible::Property::Description(
        "The model decides its effort",
    )]);
    auto.set_active(effort.is_none());
    top.append(&auto);
    let value = Label::new(None);
    value.add_css_class("detail");
    value.add_css_class("ui-detail");
    value.set_hexpand(true);
    value.set_halign(Align::End);
    top.append(&value);
    section.append(&top);

    // Both take the same room, so that the checkbox moves nothing below it.
    let stage = gtk::Stack::new();
    stage.set_transition_type(gtk::StackTransitionType::Crossfade);
    stage.set_transition_duration(120);
    let decides = Label::new(Some("The model decides."));
    decides.add_css_class("detail");
    decides.add_css_class("ui-detail");
    decides.add_css_class("decides");
    decides.set_xalign(0.0);
    decides.set_valign(Align::Start);
    stage.add_named(&decides, Some("auto"));
    let slider = slider(&levels, start);
    stage.add_named(&slider, Some("level"));
    section.append(&stage);

    let show = {
        let (stage, value, levels, at) = (stage, value, levels.clone(), at.clone());
        move |auto: bool| {
            stage.set_visible_child_name(if auto { "auto" } else { "level" });
            let level = levels.get(at.get()).filter(|_| !auto);
            value.set_text(&level.map(|l| effort_name(l)).unwrap_or_default());
        }
    };
    show(effort.is_none());
    let show = Rc::new(show);
    {
        let (show, levels, at, changed) =
            (show.clone(), levels.clone(), at.clone(), changed.clone());
        auto.connect_toggled(move |auto| {
            show(auto.is_active());
            let level = (!auto.is_active()).then(|| levels[at.get()].clone());
            if level.is_some() {
                LAST.set(level.clone());
            }
            changed(level);
        });
    }
    slider.connect_value_changed(move |slider| {
        let now = (slider.value().round().max(0.0) as usize).min(levels.len() - 1);
        if at.replace(now) == now {
            return;
        }
        let level = levels[now].clone();
        LAST.set(Some(level.clone()));
        show(false);
        changed(Some(level));
    });
    section
}

/// A slider with a named stop for each of `levels`, at `at`.
fn slider(levels: &[String], at: usize) -> gtk::Scale {
    // A range needs two ends: with one level the slider stays put.
    let last = levels.len().saturating_sub(1).max(1) as f64;
    let scale = gtk::Scale::with_range(Orientation::Horizontal, 0.0, last, 1.0);
    scale.set_sensitive(levels.len() > 1);
    scale.set_draw_value(false);
    scale.set_round_digits(0);
    scale.add_css_class("ui-slider");
    scale.add_css_class("marked");
    leave_wheel(&scale);
    scale.update_property(&[gtk::accessible::Property::Label("Effort")]);
    for (i, level) in levels.iter().enumerate() {
        scale.add_mark(
            i as f64,
            gtk::PositionType::Bottom,
            Some(effort_mark(level)),
        );
    }
    scale.set_value(at as f64);
    scale
}

/// Where the slider starts among `levels`: at the effort set, else at the one last picked, else
/// in the middle.
fn start(levels: &[String], effort: Option<&str>, last: Option<&str>) -> usize {
    let find = |wanted: Option<&str>| levels.iter().position(|l| Some(l.as_str()) == wanted);
    find(effort)
        .or_else(|| find(last))
        .unwrap_or(levels.len().saturating_sub(1) / 2)
}

/// An effort as people read it: `xhigh` is `Extra high`.
pub fn effort_name(effort: &str) -> String {
    match effort {
        "xhigh" => "Extra high".to_owned(),
        other => {
            let mut chars = other.chars();
            chars
                .next()
                .map(|c| c.to_uppercase().chain(chars).collect())
                .unwrap_or_default()
        }
    }
}

/// An effort after a model's name: `gpt-6-luna · extra high`. Auto isn't one, and has nothing there.
pub fn after_model(effort: &str) -> String {
    format!(" · {}", effort_name(effort).to_lowercase())
}

/// An effort in a mark under the slider: short.
fn effort_mark(effort: &str) -> &str {
    match effort {
        "medium" => "Med",
        "xhigh" => "XHigh",
        "minimal" => "Min",
        "low" => "Low",
        "high" => "High",
        "max" => "Max",
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_effort_after_a_models_name_is_no_heading() {
        assert_eq!(effort_name("xhigh"), "Extra high");
        assert_eq!(after_model("xhigh"), " · extra high");
        assert_eq!(after_model("medium"), " · medium");
    }

    #[test]
    fn the_slider_starts_where_it_was_or_in_the_middle() {
        let levels = ["low", "medium", "high", "xhigh", "max"].map(str::to_owned);
        assert_eq!(start(&levels, Some("max"), Some("low")), 4);
        assert_eq!(start(&levels, None, Some("low")), 0);
        assert_eq!(start(&levels, None, None), 2);
        // A level this model doesn't take.
        assert_eq!(start(&levels[..3], None, Some("max")), 1);
        assert_eq!(start(&levels[..1], None, None), 0);
    }
}
