//! A live check of a hosted OpenAI model through skyarch's own client: the request skyarchd sends
//! (an image, a strict JSON schema, OpenAI's token limit), and where the model says a mark is, to
//! see that `Profile::for_model` reads its positions right. It costs a request, so it is ignored by
//! default:
//!
//! ```sh
//! OPENAI_API_KEY=… cargo test -p skyarch-model --test live_openai -- --ignored --nocapture
//! ```
//!
//! `SKYARCH_LIVE_MODEL` names another model (gpt-6-luna by default).

use serde_json::json;
use skyarch_model::{ChatClient, Coordinates, Profile, Style, Turn, TurnModel};

const WIDTH: u32 = 800;
const HEIGHT: u32 = 600;
/// The red square: left, top, side.
const SQUARE: (u32, u32, u32) = (600, 130, 40);

/// A white image with the red square on it, as PNG.
fn image() -> Vec<u8> {
    let mut pixels = vec![255u8; (WIDTH * HEIGHT * 3) as usize];
    let (left, top, side) = SQUARE;
    for y in top..top + side {
        for x in left..left + side {
            let at = ((y * WIDTH + x) * 3) as usize;
            pixels[at..at + 3].copy_from_slice(&[220, 30, 30]);
        }
    }
    let mut png = Vec::new();
    let mut encoder = png::Encoder::new(&mut png, WIDTH, HEIGHT);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().expect("a PNG header");
    writer.write_image_data(&pixels).expect("PNG data");
    writer.finish().expect("a PNG");
    png
}

#[test]
#[ignore = "asks a hosted model: needs OPENAI_API_KEY, and costs a request"]
fn a_hosted_openai_model_answers_and_places_a_mark() {
    let key = std::env::var("OPENAI_API_KEY").expect("OPENAI_API_KEY");
    let model = std::env::var("SKYARCH_LIVE_MODEL").unwrap_or_else(|_| "gpt-6-luna".into());
    let client = ChatClient::new("https://api.openai.com", &model)
        .with_key(key)
        .with_style(Style::OpenAi);
    let schema = json!({
        "type": "object",
        "properties": {
            "x": { "type": "integer" },
            "y": { "type": "integer" },
        },
        "required": ["x", "y"],
        "additionalProperties": false,
    });
    let png = image();
    let reply = client
        .turn(&Turn {
            instructions: "You find things in screenshots. Give positions as pixels of the image \
                           as sent: x from the left edge, y from the top edge.",
            text: format!(
                "The image is {WIDTH}x{HEIGHT} pixels. Where is the centre of the red square?"
            ),
            image: Some(&png),
            files: &[],
            schema: &schema,
            max_tokens: 400,
            effort: None,
        })
        .unwrap_or_else(|e| panic!("{model}: {e}"));
    let x = reply.value["x"].as_f64().expect("x");
    let y = reply.value["y"].as_f64().expect("y");
    let profile = Profile::for_model(&model);
    let (fx, fy) = (profile.fraction(x, WIDTH), profile.fraction(y, HEIGHT));
    println!(
        "{model}: ({x}, {y}) in {:.1?}, {:?} prompt and {:?} reply tokens; read as {:?}: \
         ({:.0}, {:.0}) px",
        reply.took,
        reply.prompt_tokens,
        reply.reply_tokens,
        profile.coordinates,
        fx * f64::from(WIDTH),
        fy * f64::from(HEIGHT),
    );
    // Inside the square, give or take half its side.
    let (left, top, side) = SQUARE;
    let near = |at: f64, start: u32| {
        let start = f64::from(start);
        let margin = f64::from(side) / 2.0;
        at >= start - margin && at <= start + f64::from(side) + margin
    };
    let (px, py) = (fx * f64::from(WIDTH), fy * f64::from(HEIGHT));
    assert!(
        near(px, left) && near(py, top),
        "{model} put the square at ({x}, {y}); as {:?} that is ({px:.0}, {py:.0}), not on it",
        profile.coordinates
    );
    if profile.coordinates == Coordinates::Thousandths {
        println!("note: {model} is read as thousandths");
    }
}
