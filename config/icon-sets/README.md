# Icon sets that come with skyarch

The package puts each folder here into `/usr/share/skyarch/icon-sets`, where Settings, Icons finds it. A set is

- `<id>/set.json`: `{"name": "Glass"}`. The ID begins with `skyarch`, as in `skyarch-glass`.
- `<id>/light/<icon name>.svg` and `<id>/dark/<icon name>.svg`: an app's picture, by the `Icon=` of its desktop entry.
- `<id>/STYLE.md`: how it is drawn, for whoever draws another icon for it.

Only pictures whose licenses allow it: no changed logos that are somebody's trademark. `cargo test -p skyarch-icons`
checks each file as it checks what a person chooses (`crates/skyarch-icons/src/svg.rs`).
