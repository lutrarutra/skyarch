//! What else a program says of a notification, by name (`a{sv}`): only what is known here is read, and the rest passed
//! over where it lies, however large it is.

use std::fmt;

use serde::de::{Deserialize, Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor};
use zbus::zvariant::{Signature, Type};

use crate::picture::Sent;

#[derive(Debug, Default)]
pub struct Hints {
    pub urgency: Option<u8>,
    pub resident: bool,
    pub transient: bool,
    pub entry: String,
    pub image: Option<Sent>,
    pub image_path: String,
    pub value: Option<i32>,
    /// What KDE's programs say of the answer.
    pub reply_label: String,
    pub reply_hint: String,
}

impl Type for Hints {
    const SIGNATURE: &'static Signature =
        <std::collections::HashMap<String, zbus::zvariant::Value<'static>>>::SIGNATURE;
}

/// One value, if it is of a kind that some hint has.
#[derive(Debug)]
enum Hint {
    Number(i64),
    Yes(bool),
    Text(String),
    Image(Box<Sent>),
    Other,
}

impl<'de> Deserialize<'de> for Hint {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Hint, D::Error> {
        struct Inside;
        impl<'de> Visitor<'de> for Inside {
            type Value = Hint;

            fn expecting(&self, to: &mut fmt::Formatter<'_>) -> fmt::Result {
                to.write_str("a variant")
            }

            fn visit_seq<S: SeqAccess<'de>>(self, mut from: S) -> Result<Hint, S::Error> {
                fn next<'de, T: Deserialize<'de>, S: SeqAccess<'de>>(
                    from: &mut S,
                ) -> Result<T, S::Error> {
                    let none = || serde::de::Error::custom("a variant without its value");
                    from.next_element()?.ok_or_else(none)
                }
                let of: Signature = next(&mut from)?;
                Ok(match of.to_string().as_str() {
                    "y" => Hint::Number(next::<u8, _>(&mut from)?.into()),
                    "i" => Hint::Number(next::<i32, _>(&mut from)?.into()),
                    "u" => Hint::Number(next::<u32, _>(&mut from)?.into()),
                    "b" => Hint::Yes(next(&mut from)?),
                    "s" => Hint::Text(next(&mut from)?),
                    "(iiibiiay)" => Hint::Image(Box::new(next(&mut from)?)),
                    _ => {
                        next::<IgnoredAny, _>(&mut from)?;
                        Hint::Other
                    }
                })
            }
        }
        from.deserialize_struct("Variant", &["signature", "value"], Inside)
    }
}

impl<'de> Deserialize<'de> for Hints {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Hints, D::Error> {
        struct All;
        impl<'de> Visitor<'de> for All {
            type Value = Hints;

            fn expecting(&self, to: &mut fmt::Formatter<'_>) -> fmt::Result {
                to.write_str("hints")
            }

            fn visit_map<M: MapAccess<'de>>(self, mut from: M) -> Result<Hints, M::Error> {
                let mut hints = Hints::default();
                // The oldest name counts least.
                let mut older = None;
                while let Some((name, hint)) = from.next_entry::<String, Hint>()? {
                    match (name.as_str(), hint) {
                        ("urgency", Hint::Number(n)) => hints.urgency = u8::try_from(n).ok(),
                        ("resident", hint) => hints.resident = hint.is_yes(),
                        ("transient", hint) => hints.transient = hint.is_yes(),
                        ("desktop-entry", Hint::Text(text)) => hints.entry = text,
                        ("image-data" | "image_data", Hint::Image(image)) => {
                            hints.image = Some(*image)
                        }
                        ("icon_data", Hint::Image(image)) => older = Some(*image),
                        ("image-path" | "image_path", Hint::Text(text)) => hints.image_path = text,
                        ("value", Hint::Number(n)) => hints.value = i32::try_from(n).ok(),
                        ("x-kde-reply-placeholder-text", Hint::Text(text)) => {
                            hints.reply_hint = text
                        }
                        ("x-kde-reply-submit-button-text", Hint::Text(text)) => {
                            hints.reply_label = text
                        }
                        _ => (),
                    }
                }
                hints.image = hints.image.or(older);
                Ok(hints)
            }
        }
        from.deserialize_map(All)
    }
}

impl Hint {
    /// Some programs send a number.
    fn is_yes(&self) -> bool {
        matches!(self, Hint::Yes(true) | Hint::Number(1..))
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use zbus::zvariant::serialized::Context;
    use zbus::zvariant::{LE, Value, to_bytes};

    use super::*;

    fn read(hints: &[(&str, Value<'_>)]) -> Hints {
        let all: HashMap<&str, &Value<'_>> =
            hints.iter().map(|(name, value)| (*name, value)).collect();
        let sent = to_bytes(Context::new_dbus(LE, 0), &all).unwrap();
        sent.deserialize().unwrap().0
    }

    #[test]
    fn what_is_known_is_read_and_the_rest_passed_over() {
        let image = Value::from((1, 1, 4, true, 8, 4, vec![7_u8; 4]));
        let hints = read(&[
            ("urgency", 2_u8.into()),
            ("x-odd", vec![("a", vec![1_u32, 2])].into()),
            ("desktop-entry", "org.example.Mail".into()),
            ("resident", true.into()),
            ("transient", 1_i32.into()),
            ("image-data", image),
            ("category", "email.arrived".into()),
            ("value", 40_i32.into()),
        ]);
        assert_eq!(hints.urgency, Some(2));
        assert_eq!(hints.entry, "org.example.Mail");
        assert!(hints.resident && hints.transient);
        assert_eq!(hints.image.unwrap().6.0, [7; 4]);
        assert_eq!(hints.value, Some(40));
    }

    #[test]
    fn one_of_the_wrong_kind_counts_for_nothing() {
        let hints = read(&[
            ("urgency", "critical".into()),
            ("image-data", 1_u8.into()),
            ("desktop-entry", 5_u32.into()),
        ]);
        assert_eq!(
            (hints.urgency, hints.image, hints.entry.as_str()),
            (None, None, "")
        );
        // More than any picture has is never copied.
        let huge = Value::from((
            1024,
            1024,
            4096,
            true,
            8,
            4,
            vec![0_u8; 1024 * 1024 * 4 + 1],
        ));
        assert_eq!(read(&[("image-data", huge)]).image.unwrap().6.0.len(), 0);
    }
}
