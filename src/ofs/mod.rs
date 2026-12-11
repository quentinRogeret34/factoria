pub mod types;
pub mod validator;
pub mod yaml_span;

use std::path::Path;

pub use types::*;
pub use validator::{
    discover_factories, load_and_validate, ValidationError, ValidationReport, ValidationSummary,
};

/// Validate an OFS v0.1 factory directory, returning a structured report with `file:line` errors.
pub fn validate_factory(root: &Path) -> ValidationReport {
    let (_, report) = validator::load_and_validate(root);
    report
}

/// Load a validated OFS v0.1 factory directory. Returns all validation errors on failure.
pub fn load_factory(root: &Path) -> Result<Factory, Vec<ValidationError>> {
    let (factory, report) = validator::load_and_validate(root);
    if report.is_ok() {
        Ok(factory.expect("valid report implies parsed factory"))
    } else {
        Err(report.errors)
    }
}
