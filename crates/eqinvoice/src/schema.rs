use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex, PoisonError};

use xsd_schema::validation::{
    CollectingValidationSink, SchemaValidator, ValidationFlags, drive_quick_xml_bytes,
};
use xsd_schema::{SchemaError, SchemaSet, SchemaSetBuilder};

use crate::errors::{Result, invalid};
use crate::model::VoucherKind;
use crate::protocol::{POPULAR_BUSINESS_LEGEND, RIMPE_LEGEND, SIGNATURE_SCHEMA};

type Compiled = Arc<Mutex<SchemaSet>>;

static COMPILED: LazyLock<Mutex<HashMap<VoucherKind, Compiled>>> = LazyLock::new(Mutex::default);

fn pattern(legend: &str) -> String {
    format!("<xsd:pattern value=\"{legend}\"/>")
}

/// The SRI's schema, also admitting the popular business legend its ficha técnica requires.
fn compile(kind: VoucherKind) -> std::result::Result<SchemaSet, SchemaError> {
    let schema = &kind.facts().schema;
    let own = pattern(RIMPE_LEGEND);
    let text = schema.text.replace(&own, &(own.clone() + &pattern(POPULAR_BUSINESS_LEGEND)));
    let compiled = SchemaSetBuilder::new()
        .add_source(SIGNATURE_SCHEMA.text, SIGNATURE_SCHEMA.file)?
        .add_source(&text, schema.file)?
        .compile()?;
    Ok(compiled.into_schema_set())
}

fn compiled(kind: VoucherKind) -> Result<Compiled> {
    let mut held = COMPILED.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(found) = held.get(&kind) {
        return Ok(found.clone());
    }
    let schema = compile(kind)
        .map_err(|broken| invalid(format!("The SRI's {kind} schema does not load: {broken}")))?;
    Ok(held.entry(kind).or_insert(Arc::new(Mutex::new(schema))).clone())
}

/// The document checked against the SRI's schema, refused with every reason it gives.
pub fn validate(kind: VoucherKind, document: &[u8]) -> Result<()> {
    let compiled = compiled(kind)?;
    let schema = compiled.lock().unwrap_or_else(PoisonError::into_inner);
    let (mut errors, mut warnings) = (Vec::new(), Vec::new());
    let flags = ValidationFlags::default() & !ValidationFlags::BUILD_PSVI_TYPED_VALUES;
    let validator = SchemaValidator::new(&schema, flags);
    let mut run = validator
        .start_run(CollectingValidationSink { errors: &mut errors, warnings: &mut warnings });
    let driven = drive_quick_xml_bytes(document, &mut run, &schema);
    drop(run);
    if !errors.is_empty() {
        let reasons: Vec<_> = errors.iter().map(ToString::to_string).collect();
        return Err(invalid(reasons.join("; ")));
    }
    driven.map(drop).map_err(|broken| invalid(format!("The document does not read: {broken}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_schema_fixes_the_rimpe_legend_and_says_its_version() {
        for kind in VoucherKind::ALL {
            let schema = &kind.facts().schema;
            assert!(schema.text.contains(&pattern(RIMPE_LEGEND)), "{kind}");
            assert_eq!(schema.version().split('.').count(), 3, "{kind}");
            assert!(compile(*kind).is_ok(), "{kind}");
        }
    }
}
