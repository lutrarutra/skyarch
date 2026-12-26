//! Model timing spike (M0): how long the model takes to pick what to click, and how often it picks
//! right, for different ways of showing it the screen.
//!
//! ```text
//! cargo run --release -p skyarch-model --example timing -- URL FIXTURES RUNS VARIANT...
//! ```
//!
//! `FIXTURES` holds one directory per scene, made in the VM with `skyarch screenshot`,
//! `skyarch a11y --json` and `hyprctl -j activewindow`: `screen.png`, `controls.json`,
//! `window.json`. Variants:
//!
//! - `full:W` the whole screen, scaled to fit W×W; the model answers a position
//! - `window:W` the focused window only, scaled to fit W×W
//! - `controls` no image: the focused window's controls as a numbered list; the model answers a number
//! - `both:W` the whole screen and the numbered list
//! - `tools:W` as `full:W`, but the answer is a tool call instead of a schema-constrained reply
//! - `cache:W` as `full:W`, three requests per task with the prompt cache on: cold, the same again,
//!   and the same image with another goal
//!
//! Prints one JSON line per request, then a summary table in Markdown.

use std::fs;
use std::path::Path;
use std::time::Instant;

use base64::Engine;
use serde_json::{Value, json};

/// A goal and where its target is on screen (any of the rectangles counts).
struct Task {
    scene: &'static str,
    goal: &'static str,
    truth: &'static [[i32; 4]],
}

/// Rectangles from the accessibility tree, except for GTK 4, whose positions are off by 7 to 12
/// pixels: measured on the screenshot instead.
const TASKS: &[Task] = &[
    Task {
        scene: "ff-newtab",
        goal: "click the search box",
        truth: &[[1294, 446, 852, 52], [348, 70, 2764, 32]],
    },
    Task {
        scene: "ff-newtab",
        goal: "click the reload button",
        truth: &[[132, 66, 36, 40]],
    },
    Task {
        scene: "google",
        goal: "click the search box",
        truth: &[[1457, 504, 435, 50], [320, 70, 2744, 32]],
    },
    Task {
        scene: "google",
        goal: "click the Gmail link",
        truth: &[[3166, 143, 34, 24]],
    },
    Task {
        scene: "tiled-calc",
        goal: "click the 7 button",
        truth: &[[2234, 1218, 132, 44]],
    },
    Task {
        scene: "tiled-calc",
        goal: "click the equals button",
        truth: &[[2778, 1314, 132, 92]],
    },
    Task {
        scene: "textedit",
        goal: "click the main menu button",
        truth: &[[3338, 28, 34, 34]],
    },
];

/// Roles that take a click even when they can't take keyboard focus (Firefox's toolbar buttons).
const CLICKABLE: &[&str] = &[
    "button",
    "push button",
    "toggle button",
    "check box",
    "radio button",
    "combo box",
    "link",
    "menu item",
    "page tab",
    "entry",
];

const POSITION: &str = "x and y are in thousandths of the screenshot's width and height: 0,0 is \
the top left corner, 1000,1000 the bottom right. Give the middle of what to click.";

#[derive(Clone)]
struct Image {
    width: u32,
    height: u32,
    rgb: Vec<u8>,
}

impl Image {
    fn load(path: &Path) -> Image {
        let decoder = png::Decoder::new(std::io::BufReader::new(
            fs::File::open(path).unwrap_or_else(|e| panic!("{}: {e}", path.display())),
        ));
        let mut reader = decoder.read_info().expect("a PNG");
        let mut data = vec![0; reader.output_buffer_size().expect("a size")];
        let info = reader.next_frame(&mut data).expect("a frame");
        let channels = info.color_type.samples();
        let rgb = data[..info.buffer_size()]
            .chunks_exact(channels)
            .flat_map(|px| [px[0], px[1], px[2]])
            .collect();
        Image {
            width: info.width,
            height: info.height,
            rgb,
        }
    }

    fn crop(&self, [x, y, w, h]: [i32; 4]) -> Image {
        let (x, y, w, h) = (x as usize, y as usize, w as usize, h as usize);
        let mut rgb = Vec::with_capacity(w * h * 3);
        for row in y..y + h {
            let start = (row * self.width as usize + x) * 3;
            rgb.extend_from_slice(&self.rgb[start..start + w * 3]);
        }
        Image {
            width: w as u32,
            height: h as u32,
            rgb,
        }
    }

    /// Scales down to fit `max`×`max`, averaging the source pixels under each target pixel.
    fn fit(&self, max: u32) -> Image {
        let scale = (f64::from(max) / f64::from(self.width.max(self.height))).min(1.0);
        let width = ((f64::from(self.width) * scale).round() as u32).max(1);
        let height = ((f64::from(self.height) * scale).round() as u32).max(1);
        let mut rgb = Vec::with_capacity(width as usize * height as usize * 3);
        for ty in 0..height {
            let y0 = ty * self.height / height;
            let y1 = ((ty + 1) * self.height / height).max(y0 + 1);
            for tx in 0..width {
                let x0 = tx * self.width / width;
                let x1 = ((tx + 1) * self.width / width).max(x0 + 1);
                let mut sum = [0u32; 3];
                for sy in y0..y1 {
                    for sx in x0..x1 {
                        let i = (sy * self.width + sx) as usize * 3;
                        for c in 0..3 {
                            sum[c] += u32::from(self.rgb[i + c]);
                        }
                    }
                }
                let n = (y1 - y0) * (x1 - x0);
                rgb.extend(sum.map(|s| (s / n) as u8));
            }
        }
        Image { width, height, rgb }
    }

    fn png(&self) -> Vec<u8> {
        let mut out = Vec::new();
        let mut encoder = png::Encoder::new(&mut out, self.width, self.height);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::Fast);
        encoder
            .write_header()
            .and_then(|mut w| w.write_image_data(&self.rgb))
            .expect("PNG encoding");
        out
    }
}

struct Control {
    line: String,
    rect: [i32; 4],
}

struct Scene {
    screen: Image,
    /// The focused window: x, y, width, height.
    window: [i32; 4],
    title: String,
    class: String,
    controls: Vec<Control>,
}

impl Scene {
    fn load(dir: &Path) -> Scene {
        let read = |name: &str| -> Value {
            serde_json::from_str(&fs::read_to_string(dir.join(name)).expect(name)).expect(name)
        };
        let window = read("window.json");
        let at = |v: &Value, i: usize| v[i].as_i64().expect("a number") as i32;
        let controls = read("controls.json")["controls"]
            .as_array()
            .expect("controls")
            .iter()
            .filter(|c| {
                let states = c["states"].as_array().cloned().unwrap_or_default();
                let has = |s: &str| states.iter().any(|v| v == s);
                let clickable = CLICKABLE.contains(&c["role"].as_str().unwrap_or(""));
                c["rect"].is_array() && (has("focusable") || has("editable") || clickable)
            })
            .enumerate()
            .map(|(i, c)| {
                let states = c["states"].as_array().cloned().unwrap_or_default();
                let mut line = format!("[{}] {}", i + 1, c["role"].as_str().unwrap_or("?"));
                let name = c["name"].as_str().unwrap_or("");
                if !name.is_empty() {
                    line += &format!(" {name:?}");
                }
                for state in ["focused", "editable"] {
                    if states.iter().any(|v| v == state) {
                        line += &format!(" ({state})");
                    }
                }
                let r = &c["rect"];
                Control {
                    line,
                    rect: [at(r, 0), at(r, 1), at(r, 2), at(r, 3)],
                }
            })
            .collect();
        Scene {
            screen: Image::load(&dir.join("screen.png")),
            window: [
                at(&window["at"], 0),
                at(&window["at"], 1),
                at(&window["size"], 0),
                at(&window["size"], 1),
            ],
            title: window["title"].as_str().unwrap_or("").to_owned(),
            class: window["class"].as_str().unwrap_or("").to_owned(),
            controls,
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum Variant {
    Full(u32),
    Window(u32),
    Controls,
    Both(u32),
    Mixed(u32),
    Tools(u32),
    Cache(u32),
}

impl Variant {
    fn parse(text: &str) -> Variant {
        let (name, size) = text.split_once(':').unwrap_or((text, "0"));
        let size: u32 = size.parse().expect("a size");
        match name {
            "full" => Variant::Full(size),
            "window" => Variant::Window(size),
            "controls" => Variant::Controls,
            "both" => Variant::Both(size),
            "mixed" => Variant::Mixed(size),
            "tools" => Variant::Tools(size),
            "cache" => Variant::Cache(size),
            _ => panic!("unknown variant {text}"),
        }
    }
}

/// What one request showed the model, and how to read its answer.
struct Prompt {
    instructions: String,
    text: String,
    png: Option<Vec<u8>>,
    image_size: Option<(u32, u32)>,
    encode_ms: f64,
    /// Screen position of the image's top left corner, and screen pixels per image pixel.
    origin: (f64, f64),
    scale: f64,
    /// The answer is a control number.
    controls: bool,
    /// The answer is a control number or a position.
    mixed: bool,
    tools: bool,
}

fn prompt(variant: Variant, scene: &Scene, task: &Task) -> Prompt {
    let window = format!("Focused window: {} {:?}", scene.class, scene.title);
    let list = || {
        let lines: Vec<&str> = scene.controls.iter().map(|c| c.line.as_str()).collect();
        lines.join("\n")
    };
    let image = |source: &Image, max: u32, origin: (f64, f64)| {
        let started = Instant::now();
        let scaled = source.fit(max);
        let png = scaled.png();
        let scale = f64::from(source.width) / f64::from(scaled.width);
        (
            png,
            (scaled.width, scaled.height),
            started.elapsed().as_secs_f64() * 1000.0,
            origin,
            scale,
        )
    };
    let (instructions, text, shown, controls) = match variant {
        Variant::Full(max) | Variant::Tools(max) | Variant::Cache(max) => (
            format!(
                "You operate a Linux desktop for the user. You see a screenshot of the screen. \
                 Reply with where to click to reach the goal. {POSITION}"
            ),
            format!("Goal: {}\n{window}", task.goal),
            Some(image(&scene.screen, max, (0.0, 0.0))),
            false,
        ),
        Variant::Window(max) => {
            let [x, y, _, _] = scene.window;
            (
                format!(
                    "You operate a Linux desktop for the user. You see a screenshot of the focused \
                     window. Reply with where to click in it to reach the goal. {POSITION}"
                ),
                format!("Goal: {}\n{window}", task.goal),
                Some(image(
                    &scene.screen.crop(scene.window),
                    max,
                    (f64::from(x), f64::from(y)),
                )),
                false,
            )
        }
        Variant::Controls => (
            "You operate a Linux desktop for the user. You get the focused window's controls as a \
             numbered list. Reply with the number of the control to click to reach the goal."
                .to_owned(),
            format!("Goal: {}\n{window}\nIts controls:\n{}", task.goal, list()),
            None,
            true,
        ),
        Variant::Both(max) => (
            "You operate a Linux desktop for the user. You see a screenshot of the screen and the \
             focused window's controls as a numbered list. Reply with the number of the control \
             to click to reach the goal."
                .to_owned(),
            format!("Goal: {}\n{window}\nIts controls:\n{}", task.goal, list()),
            Some(image(&scene.screen, max, (0.0, 0.0))),
            true,
        ),
        Variant::Mixed(max) => (
            format!(
                "You operate a Linux desktop for the user. You see a screenshot of the screen and                  the focused window's controls as a numbered list. Reply with the number of the                  control to click to reach the goal, or, if it is not in the list, where to click                  on the screenshot. {POSITION}"
            ),
            format!("Goal: {}\n{window}\nIts controls:\n{}", task.goal, list()),
            Some(image(&scene.screen, max, (0.0, 0.0))),
            false,
        ),
    };
    let (png, image_size, encode_ms, origin, scale) = match shown {
        Some((png, size, ms, origin, scale)) => (Some(png), Some(size), ms, origin, scale),
        None => (None, None, 0.0, (0.0, 0.0), 1.0),
    };
    Prompt {
        instructions,
        text,
        png,
        image_size,
        encode_ms,
        origin,
        scale,
        controls,
        mixed: matches!(variant, Variant::Mixed(_)),
        tools: matches!(variant, Variant::Tools(_)),
    }
}

fn body(model: &str, p: &Prompt, controls: usize, cache: bool) -> Value {
    let mut content = Vec::new();
    // The image first, so that a request with the same image and another goal shares its prefix.
    if let Some(png) = &p.png {
        let data = base64::engine::general_purpose::STANDARD.encode(png);
        content.push(json!({
            "type": "image_url",
            "image_url": { "url": format!("data:image/png;base64,{data}") },
        }));
    }
    content.push(json!({ "type": "text", "text": p.text }));
    let position = json!({
        "type": "object",
        "properties": {
            "x": { "type": "integer", "minimum": 0, "maximum": 1000 },
            "y": { "type": "integer", "minimum": 0, "maximum": 1000 },
        },
        "required": ["x", "y"],
        "additionalProperties": false,
    });
    let mut body = json!({
        "model": model,
        "messages": [
            { "role": "system", "content": p.instructions },
            { "role": "user", "content": content },
        ],
        "temperature": 0,
        "max_tokens": 60,
        "cache_prompt": cache,
    });
    // A model that thinks first (server started with `--reasoning on`) needs room for it:
    // TIMING_MAX_TOKENS sets the cap for every request.
    let max_tokens = std::env::var("TIMING_MAX_TOKENS")
        .ok()
        .and_then(|v| v.parse::<u32>().ok());
    if let Some(n) = max_tokens {
        body["max_tokens"] = json!(n);
    }
    if p.tools {
        // Some chat templates write tool calls as XML (Qwen 3.5 and later), which takes more
        // tokens than the JSON reply: 60 cut their calls off mid-argument.
        body["max_tokens"] = json!(max_tokens.unwrap_or(200));
        body["tools"] = json!([{
            "type": "function",
            "function": {
                "name": "click",
                "description": "Click at a position on the screenshot.",
                "parameters": position,
            },
        }]);
        body["tool_choice"] = json!("required");
    } else {
        let control = json!({
            "type": "object",
            "properties": {
                "control": { "type": "integer", "minimum": 1, "maximum": controls },
            },
            "required": ["control"],
            "additionalProperties": false,
        });
        let schema = if p.controls {
            control
        } else if p.mixed {
            json!({ "anyOf": [control, position] })
        } else {
            position
        };
        body["response_format"] = json!({
            "type": "json_schema",
            "json_schema": { "name": "reply", "strict": true, "schema": schema },
        });
    }
    body
}

/// Where the answer clicks on screen, or why there is none.
fn answer(p: &Prompt, scene: &Scene, message: &Value) -> Result<(i32, i32), String> {
    let reply: Value = if p.tools {
        let arguments = message["tool_calls"][0]["function"]["arguments"]
            .as_str()
            .ok_or_else(|| format!("no tool call in {message}"))?;
        serde_json::from_str(arguments).map_err(|e| format!("{e}: {arguments}"))?
    } else {
        let content = message["content"]
            .as_str()
            .ok_or_else(|| format!("no content in {message}"))?;
        serde_json::from_str(content).map_err(|e| format!("{e}: {content}"))?
    };
    if p.controls || (p.mixed && reply.get("control").is_some()) {
        let n = reply["control"]
            .as_u64()
            .ok_or_else(|| format!("no control in {reply}"))?;
        let control = scene
            .controls
            .get(n as usize - 1)
            .ok_or_else(|| format!("no control {n}"))?;
        let [x, y, w, h] = control.rect;
        return Ok((x + w / 2, y + h / 2));
    }
    let (w, h) = p.image_size.expect("an image");
    let coordinate = |key: &str, size: u32| {
        reply[key]
            .as_f64()
            .map(|v| v / 1000.0 * f64::from(size))
            .ok_or_else(|| format!("no {key} in {reply}"))
    };
    let x = p.origin.0 + coordinate("x", w)? * p.scale;
    let y = p.origin.1 + coordinate("y", h)? * p.scale;
    Ok((x.round() as i32, y.round() as i32))
}

fn hit(truth: &[[i32; 4]], (x, y): (i32, i32)) -> bool {
    truth
        .iter()
        .any(|&[rx, ry, rw, rh]| x >= rx && x < rx + rw && y >= ry && y < ry + rh)
}

struct Row {
    variant: String,
    ok: bool,
    hit: bool,
    wall_ms: f64,
    prompt_n: f64,
    prompt_ms: f64,
    predicted_ms: f64,
    png_bytes: usize,
    encode_ms: f64,
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [url, fixtures, runs, variants @ ..] = args.as_slice() else {
        eprintln!("usage: timing URL FIXTURES RUNS VARIANT...");
        std::process::exit(2);
    };
    let runs: usize = runs.parse().expect("a number of runs");
    let url = url.trim_end_matches('/');
    let models: Value = ureq::get(format!("{url}/v1/models"))
        .call()
        .expect("the model server")
        .body_mut()
        .read_json()
        .expect("JSON");
    let model = models["data"][0]["id"]
        .as_str()
        .expect("a model")
        .to_owned();
    eprintln!("model {model}");
    let mut scenes = std::collections::BTreeMap::new();
    for task in TASKS {
        scenes
            .entry(task.scene)
            .or_insert_with(|| Scene::load(&Path::new(fixtures).join(task.scene)));
    }
    let mut rows = Vec::new();
    for name in variants {
        let variant = Variant::parse(name);
        for task in TASKS {
            let scene = &scenes[task.scene];
            let p = prompt(variant, scene, task);
            let requests: Vec<(String, Value)> = match variant {
                Variant::Cache(_) => {
                    let mut other = prompt(variant, scene, task);
                    other.text = other.text.replacen("Goal: ", "Goal: please ", 1);
                    // Only the first can be cold: anything in the cache from before would help it.
                    let cold = body(&model, &p, scene.controls.len(), false);
                    vec![
                        (format!("{name} cold"), cold),
                        (
                            format!("{name} same"),
                            body(&model, &p, scene.controls.len(), true),
                        ),
                        (
                            format!("{name} same again"),
                            body(&model, &p, scene.controls.len(), true),
                        ),
                        (
                            format!("{name} new goal"),
                            body(&model, &other, scene.controls.len(), true),
                        ),
                    ]
                }
                _ => (0..runs)
                    .map(|_| (name.clone(), body(&model, &p, scene.controls.len(), false)))
                    .collect(),
            };
            for (label, request) in requests {
                let started = Instant::now();
                let response = ureq::post(format!("{url}/v1/chat/completions"))
                    .config()
                    .http_status_as_error(false)
                    .build()
                    .send_json(&request);
                let wall_ms = started.elapsed().as_secs_f64() * 1000.0;
                let reply: Value = match response {
                    Ok(mut r) => r.body_mut().read_json().unwrap_or(Value::Null),
                    Err(e) => json!({ "error": e.to_string() }),
                };
                let timings = &reply["timings"];
                let result = answer(&p, scene, &reply["choices"][0]["message"]);
                let row = Row {
                    variant: label.clone(),
                    ok: result.is_ok(),
                    hit: result.as_ref().is_ok_and(|&at| hit(task.truth, at)),
                    wall_ms,
                    prompt_n: timings["prompt_n"].as_f64().unwrap_or(f64::NAN),
                    prompt_ms: timings["prompt_ms"].as_f64().unwrap_or(f64::NAN),
                    predicted_ms: timings["predicted_ms"].as_f64().unwrap_or(f64::NAN),
                    png_bytes: p.png.as_ref().map_or(0, Vec::len),
                    encode_ms: p.encode_ms,
                };
                println!(
                    "{}",
                    json!({
                        "variant": label,
                        "scene": task.scene,
                        "goal": task.goal,
                        "image": p.image_size,
                        "png_bytes": row.png_bytes,
                        "encode_ms": p.encode_ms.round(),
                        "wall_ms": wall_ms.round(),
                        "timings": timings,
                        "usage": reply["usage"],
                        "answer": result.as_ref().map(|&(x, y)| json!([x, y]))
                            .unwrap_or_else(|e| json!(e)),
                        "hit": row.hit,
                        "reply": reply["choices"][0]["message"]["content"],
                        "error": reply.get("error"),
                    })
                );
                rows.push(row);
            }
        }
    }
    summary(&rows);
}

fn median(mut values: Vec<f64>) -> f64 {
    values.retain(|v| v.is_finite());
    if values.is_empty() {
        return f64::NAN;
    }
    values.sort_by(f64::total_cmp);
    values[values.len() / 2]
}

fn summary(rows: &[Row]) {
    println!(
        "\n| Variant | Right | Valid | Wall (median) | Prompt tokens | Prompt ms | Reply ms | PNG | Scale+encode |"
    );
    println!("|---|---|---|---|---|---|---|---|---|");
    let mut names: Vec<&str> = Vec::new();
    for row in rows {
        if !names.contains(&row.variant.as_str()) {
            names.push(&row.variant);
        }
    }
    for name in names {
        let of: Vec<&Row> = rows.iter().filter(|r| r.variant == name).collect();
        let m = |f: &dyn Fn(&Row) -> f64| median(of.iter().map(|r| f(r)).collect());
        println!(
            "| {name} | {}/{} | {}/{} | {:.0} ms | {:.0} | {:.0} | {:.0} | {:.0} KB | {:.0} ms |",
            of.iter().filter(|r| r.hit).count(),
            of.len(),
            of.iter().filter(|r| r.ok).count(),
            of.len(),
            m(&|r| r.wall_ms),
            m(&|r| r.prompt_n),
            m(&|r| r.prompt_ms),
            m(&|r| r.predicted_ms),
            m(&|r| r.png_bytes as f64) / 1024.0,
            m(&|r| r.encode_ms),
        );
    }
}
