use serde::de::DeserializeSeed;
use serde::ser::Serialize;

use super::*;

impl Serialize for Variant {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        match self {
            Variant::Null => serializer.serialize_none(),
            Variant::Number(v) => v.serialize(serializer),
            // `JSON.stringify` gives `null` for a non-finite number and `{}` for an `Error`.
            Variant::NonFinite(_) => serializer.serialize_none(),
            Variant::Error(_) => serializer.serialize_map(Some(0))?.end(),
            Variant::String(v) => serializer.serialize_str(v),
            Variant::Bool(v) => serializer.serialize_bool(*v),
            Variant::Bytes(v) => {
                let mut seq = serializer.serialize_seq(Some(v.len()))?;
                for item in v {
                    seq.serialize_element(item)?;
                }
                seq.end()
            }
            Variant::Regexp(v) => serializer.serialize_str(v.as_str()),
            Variant::Date(v) => match v.duration_since(UNIX_EPOCH) {
                Ok(ts) => serializer.serialize_u64(ts.as_millis() as u64),
                Err(before) => serializer.serialize_i64(-(before.duration().as_millis() as i64)),
            },
            Variant::Array(v) => {
                let mut seq = serializer.serialize_seq(Some(v.len()))?;
                for item in v {
                    seq.serialize_element(item)?;
                }
                seq.end()
            }
            Variant::Object(v) => {
                let mut map = serializer.serialize_map(Some(v.len()))?;
                for (k, v) in v {
                    map.serialize_entry(k, v)?;
                }
                map.end()
            }
        }
    }
}

impl<'de> Deserialize<'de> for Variant {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        VariantVisitor::<true>.deserialize(deserializer)
    }
}

impl Variant {
    /// `JSON.parse`. An object such as `{"type":"Buffer","data":[]}` stays an object.
    pub fn from_json_str(text: &str) -> serde_json::Result<Variant> {
        let mut deserializer = serde_json::Deserializer::from_str(text);
        let value = VariantVisitor::<false>.deserialize(&mut deserializer)?;
        deserializer.end()?;
        Ok(value)
    }
}

/// `BUFFERS`: the JSON form of a Node.js `Buffer` becomes bytes.
#[derive(Clone, Copy)]
struct VariantVisitor<const BUFFERS: bool>;

impl<'de, const BUFFERS: bool> de::DeserializeSeed<'de> for VariantVisitor<BUFFERS> {
    type Value = Variant;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Variant, D::Error> {
        deserializer.deserialize_any(self)
    }
}

impl<'de, const BUFFERS: bool> de::Visitor<'de> for VariantVisitor<BUFFERS> {
    type Value = Variant;

    fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        write!(formatter, "a valid Variant value")
    }

    fn visit_unit<E>(self) -> Result<Variant, E>
    where
        E: de::Error,
    {
        Ok(Variant::Null)
    }

    fn visit_bool<E>(self, value: bool) -> Result<Variant, E>
    where
        E: de::Error,
    {
        Ok(Variant::Bool(value))
    }

    fn visit_i64<E>(self, value: i64) -> Result<Variant, E>
    where
        E: de::Error,
    {
        Ok(Variant::Number(value.into()))
    }

    fn visit_u64<E>(self, value: u64) -> Result<Variant, E>
    where
        E: de::Error,
    {
        Ok(Variant::Number(value.into()))
    }

    fn visit_f64<E>(self, value: f64) -> Result<Variant, E>
    where
        E: de::Error,
    {
        Ok(Variant::from(value))
    }

    fn visit_str<E>(self, value: &str) -> Result<Variant, E>
    where
        E: de::Error,
    {
        Ok(Variant::String(value.to_owned()))
    }

    fn visit_string<E>(self, value: String) -> Result<Variant, E>
    where
        E: de::Error,
    {
        Ok(Variant::String(value))
    }

    fn visit_bytes<E>(self, value: &[u8]) -> Result<Variant, E>
    where
        E: de::Error,
    {
        Ok(Variant::Bytes(value.to_vec()))
    }

    fn visit_seq<A>(self, mut seq: A) -> Result<Variant, A::Error>
    where
        A: de::SeqAccess<'de>,
    {
        let mut vec = Vec::new();
        while let Some(item) = seq.next_element_seed(self)? {
            vec.push(item);
        }
        Ok(Variant::Array(vec))
    }

    fn visit_map<A>(self, mut map: A) -> Result<Variant, A::Error>
    where
        A: de::MapAccess<'de>,
    {
        let mut object = indexmap::IndexMap::new();
        while let Some(key) = map.next_key::<String>()? {
            object.insert(key, map.next_value_seed(self)?);
        }
        if BUFFERS && matches!(object.get("type"), Some(Variant::String(kind)) if kind == "Buffer") {
            let data = object.get("data").ok_or_else(|| de::Error::missing_field("data"))?;
            let Variant::Array(data) = data else {
                return Err(de::Error::custom("Buffer data must be an array"));
            };
            return Variant::bytes_from_vec(data).map_err(de::Error::custom);
        }
        Ok(Variant::Object(object.into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn from_json_str_gives_the_same_value_as_serde_json() {
        let text =
            r#"{"b":1,"a":[1.0,-2,1.5,1e300,18446744073709551615,null,true,"é\n"],"b":{"type":"Buffer","data":[1]}}"#;
        let value = Variant::from_json_str(text).unwrap();
        assert_eq!(value, Variant::from(serde_json::from_str::<serde_json::Value>(text).unwrap()));
        assert_eq!(value.as_object().unwrap().keys().collect::<Vec<_>>(), ["b", "a"]);
        for wrong in ["", "{", "[1,]", "1 2", "{\"a\"}"] {
            let error = serde_json::from_str::<serde_json::Value>(wrong).unwrap_err().to_string();
            assert_eq!(Variant::from_json_str(wrong).unwrap_err().to_string(), error);
        }
    }
}
