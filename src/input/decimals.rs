//! Preserve source decimal lexemes when substituting replica counts or
//! deserializing scalar-or-map quantities. The first pass establishes types.
use super::Value;
use serde::{
    Deserialize, Deserializer,
    de::{self, DeserializeSeed, MapAccess, SeqAccess, Visitor},
};
pub(crate) fn preserve(text: &str, tree: &mut Value) -> Result<(), String> {
    Exact(tree)
        .deserialize(serde_yaml_ng::Deserializer::from_str(text))
        .map_err(|e| e.to_string())
}
struct Exact<'a>(&'a mut Value);
impl<'de> DeserializeSeed<'de> for Exact<'_> {
    type Value = ();
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<(), D::Error> {
        match self.0 {
            Value::Mapping(_) => d.deserialize_map(self),
            Value::Sequence(_) => d.deserialize_seq(self),
            Value::Number(n) if n.is_f64() => {
                *self.0 = Value::String(String::deserialize(d)?);
                Ok(())
            }
            _ => de::IgnoredAny::deserialize(d).map(|_| ()),
        }
    }
}
impl<'de> Visitor<'de> for Exact<'_> {
    type Value = ();
    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the validated document")
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
        while let Some(k) = map.next_key::<String>()? {
            let v = self
                .0
                .get_mut(k)
                .ok_or_else(|| de::Error::custom("inconsistent YAML key"))?;
            map.next_value_seed(Exact(v))?;
        }
        Ok(())
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
        for v in self.0.as_sequence_mut().unwrap() {
            seq.next_element_seed(Exact(v))?
                .ok_or_else(|| de::Error::custom("short YAML sequence"))?;
        }
        Ok(())
    }
}
