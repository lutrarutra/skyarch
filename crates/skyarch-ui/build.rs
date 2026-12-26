//! Builds the icons into the crate: every file in `data/icons/scalable`, and the skyarch mark from
//! `branding/`. A new icon needs only its file there.

use std::fmt::Write as _;
use std::path::Path;
use std::{env, fs};

const ICONS: &str = "data/icons";

fn main() {
    let mut files = Vec::new();
    for folder in ["scalable/actions", "scalable/apps"] {
        let path = Path::new(ICONS).join(folder);
        println!("cargo:rerun-if-changed={}", path.display());
        for entry in fs::read_dir(&path).expect("the icons") {
            let name = entry.expect("an icon").file_name();
            let name = name.to_str().expect("a plain name");
            if name.ends_with(".svg") {
                files.push(format!("{folder}/{name}"));
            }
        }
    }
    files.sort();
    let mut list = String::from("<gresources><gresource prefix=\"/ai/skyarch/Ui/icons\">\n");
    for file in files {
        writeln!(list, "<file preprocess=\"xml-stripblanks\">{file}</file>").expect("a string");
    }
    list.push_str(
        "<file alias=\"scalable/apps/skyarch.svg\" preprocess=\"xml-stripblanks\">\
         skyarch-mark.svg</file>\n</gresource></gresources>\n",
    );
    let out = env::var("OUT_DIR").expect("cargo sets it");
    let xml = Path::new(&out).join("skyarch-ui.gresource.xml");
    fs::write(&xml, list).expect("the list of icons");
    glib_build_tools::compile_resources(
        &[ICONS, "../../branding"],
        xml.to_str().expect("a plain path"),
        "skyarch-ui.gresource",
    );
}
