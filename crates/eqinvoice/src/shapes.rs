use std::borrow::Cow;

use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};

macro_rules! written {
    ($(#[$meta:meta])* $name:ident as $format:literal) => {
        $(#[$meta])*
        pub struct $name;

        impl JsonSchema for $name {
            fn inline_schema() -> bool {
                true
            }

            fn schema_name() -> Cow<'static, str> {
                stringify!($name).into()
            }

            fn json_schema(_: &mut SchemaGenerator) -> Schema {
                json_schema!({ "type": "string", "format": $format })
            }
        }
    };
}

written! {
    /// The JSON schema of a day, such as 2026-11-01.
    Day as "date"
}

written! {
    /// The JSON schema of an instant in ISO 8601.
    Instant as "date-time"
}
