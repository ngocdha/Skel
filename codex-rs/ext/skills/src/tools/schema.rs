use codex_protocol::json_schema::draft2019_09;
use codex_protocol::json_schema::without_optional_nulls;
use schemars::JsonSchema;
use schemars::generate::SchemaSettings;
use serde_json::Map;
use serde_json::Value;

pub(super) fn input_schema_for<T: JsonSchema>() -> Value {
    schema_for::<T>(without_optional_nulls(draft2019_09()))
}

pub(super) fn output_schema_for<T: JsonSchema>() -> Value {
    schema_for::<T>(draft2019_09())
}

fn schema_for<T: JsonSchema>(settings: SchemaSettings) -> Value {
    let schema = settings
        .with(|settings| settings.inline_subschemas = true)
        .into_generator()
        .into_root_schema_for::<T>();
    let schema_value = serde_json::to_value(schema)
        .unwrap_or_else(|err| panic!("generated skill tool schema should serialize: {err}"));
    let Value::Object(mut schema_object) = schema_value else {
        unreachable!("root tool schema must be an object");
    };

    let mut tool_schema = Map::new();
    for key in [
        "properties",
        "required",
        "type",
        "additionalProperties",
        "$defs",
        "definitions",
    ] {
        if let Some(value) = schema_object.remove(key) {
            tool_schema.insert(key.to_string(), value);
        }
    }
    Value::Object(tool_schema)
}
