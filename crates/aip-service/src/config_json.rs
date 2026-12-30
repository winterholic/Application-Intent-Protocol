//! Operator configuration has one meaning: never collapse repeated object keys.
//! Keep the typed parser as the authority for types, required fields and
//! redacted diagnostics; this second bounded pass checks free-form maps too.
use serde::de::{self, Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};
use serde_json::Value;
use std::{collections::HashSet, fmt};

struct UniqueKeys;

impl<'de> Deserialize<'de> for UniqueKeys {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(UniqueVisitor)
    }
}

struct UniqueVisitor;

impl<'de> Visitor<'de> for UniqueVisitor {
    type Value = UniqueKeys;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("JSON without repeated object keys")
    }

    fn visit_bool<E: de::Error>(self, _: bool) -> Result<Self::Value, E> {
        Ok(UniqueKeys)
    }

    fn visit_i64<E: de::Error>(self, _: i64) -> Result<Self::Value, E> {
        Ok(UniqueKeys)
    }

    fn visit_u64<E: de::Error>(self, _: u64) -> Result<Self::Value, E> {
        Ok(UniqueKeys)
    }

    fn visit_f64<E: de::Error>(self, _: f64) -> Result<Self::Value, E> {
        Ok(UniqueKeys)
    }

    fn visit_str<E: de::Error>(self, _: &str) -> Result<Self::Value, E> {
        Ok(UniqueKeys)
    }

    fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
        Ok(UniqueKeys)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
        while seq.next_element::<UniqueKeys>()?.is_some() {}
        Ok(UniqueKeys)
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut keys = HashSet::new();
        while let Some(key) = map.next_key::<String>()? {
            if !keys.insert(key) {
                // The offending key can itself contain a secret. Do not echo it.
                return Err(de::Error::custom("duplicate object key"));
            }
            map.next_value::<UniqueKeys>()?;
        }
        Ok(UniqueKeys)
    }
}

pub(super) fn require_unique_keys(source: &str) -> Result<(), Value> {
    serde_json::from_str::<UniqueKeys>(source)
        .map(|_| ())
        .map_err(|error| super::error("BAD_CONFIG", &format!("설정 JSON 객체 키 중복 또는 구조 오류 (줄 {}, 열 {})", error.line(), error.column())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duplicate_detection_is_recursive_and_uses_decoded_keys() {
        for invalid in [
            r#"{"x":1,"x":2}"#,
            r#"{"settings":[{"private-marker":"first","private-marker":"second"}]}"#,
            r#"{"queues":{"jobs":1,"\u006aobs":2}}"#,
            r#"{"a":{"x":null,"x":false}}"#,
        ] {
            let error = require_unique_keys(invalid).unwrap_err();
            assert_eq!(error["code"], "BAD_CONFIG");
            assert!(!error.to_string().contains("private-marker"));
            assert!(!error.to_string().contains("first"));
            assert!(!error.to_string().contains("second"));
        }
        for valid in [
            r#"{"a":{"x":1},"b":{"x":2}}"#,
            r#"[{"x":1},{"x":2}]"#,
            r#"{"x":null,"y":true,"z":-1.5e9,"t":"text","u":[]}"#,
            r#"{"queues":{"Jobs":1,"jobs":2}}"#,
        ] {
            require_unique_keys(valid).unwrap();
        }
    }

    #[test]
    fn service_parser_rejects_ambiguous_dynamic_maps() {
        let base =
            r#""schema":"aip_config_keys","auth":{"issuer":"https://issuer.example","audience":"aip","jwks":{"kind":"file","path":"jwks.json"}}"#;
        for extra in [
            r#""job_pools":{"default":1,"default":2}"#,
            r#""job_pools":{"default":1,"\u0064efault":2}"#,
            r#""workers":{"directory":"extensions","language":"node","environment":{"CUSTOM":"first","CUSTOM":"second"}}"#,
        ] {
            let text = format!("{{{base},{extra}}}");
            // Typed deserialization by itself accepts these maps. This pins
            // the regression to the shared service loader, not just the visitor.
            assert!(serde_json::from_str::<super::super::Config>(&text).is_ok());
            let error = super::super::parse_configuration(&text).err().unwrap();
            assert_eq!(error["code"], "BAD_CONFIG");
            for marker in ["CUSTOM", "first", "second"] {
                assert!(!error.to_string().contains(marker));
            }
        }
    }
}
