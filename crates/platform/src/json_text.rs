//! A `JSON` column read and written as text.
//!
//! MySQL sends a `JSON` column as a type of its own, which sqlx reads only
//! with its `json` feature. Selecting `CAST(col AS CHAR) AS col` and decoding
//! into [`JsonText`] reads the value from the text MySQL gives (the text
//! Django's driver parsed, so objects keep MySQL's key order); binding a
//! [`JsonText`] sends the value's JSON text, which MySQL parses into the
//! column.

use serde_json::Value;
use sqlx::encode::IsNull;
use sqlx::error::BoxDynError;
use sqlx::mysql::{MySql, MySqlTypeInfo, MySqlValueRef};
use sqlx::{Decode, Encode, Type};

/// A JSON value of a `JSON` column, read through `CAST(... AS CHAR)`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct JsonText(pub Value);

impl Type<MySql> for JsonText {
    fn type_info() -> MySqlTypeInfo {
        <str as Type<MySql>>::type_info()
    }

    fn compatible(ty: &MySqlTypeInfo) -> bool {
        <str as Type<MySql>>::compatible(ty)
    }
}

impl<'r> Decode<'r, MySql> for JsonText {
    fn decode(value: MySqlValueRef<'r>) -> Result<Self, BoxDynError> {
        let text = <&str as Decode<MySql>>::decode(value)?;
        Ok(Self(serde_json::from_str(text)?))
    }
}

impl Encode<'_, MySql> for JsonText {
    fn encode_by_ref(&self, buf: &mut Vec<u8>) -> Result<IsNull, BoxDynError> {
        <&str as Encode<MySql>>::encode_by_ref(&self.0.to_string().as_str(), buf)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_value_is_sent_as_its_json_text() {
        let mut buf = Vec::new();
        let sent = JsonText(json!({"b": 1, "a": ["x"]})).encode_by_ref(&mut buf).unwrap();
        assert!(matches!(sent, IsNull::No));
        let text = br#"{"b":1,"a":["x"]}"#;
        assert_eq!(buf[0] as usize, text.len(), "a length-prefixed string");
        assert_eq!(&buf[1..], text);
    }

    #[test]
    fn a_string_is_sent_quoted() {
        let mut buf = Vec::new();
        let sent = JsonText(json!("a\"b")).encode_by_ref(&mut buf).unwrap();
        assert!(matches!(sent, IsNull::No));
        assert_eq!(&buf[1..], br#""a\"b""#, "MySQL parses the text: a bare string is not JSON");
    }

    #[test]
    fn it_reads_and_binds_as_text() {
        use sqlx::TypeInfo;
        assert_eq!(JsonText::type_info().name(), <String as Type<MySql>>::type_info().name());
        assert_eq!(JsonText::default(), JsonText(Value::Null));
    }
}
