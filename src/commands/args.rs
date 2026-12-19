//! Strict readers for JSON arguments, shared by `mcp_serve` and `batch`.
//!
//! Both surfaces take a JSON object of arguments and both had their own
//! `wrong_type`, `flag`, `text`, `required_text` and `count`, written for the
//! same purpose. The copies drifted: the batch copy interpolated the caller's
//! *value* into the error where the MCP copy named only its *type*, and the
//! two disagreed on wording. Neither returned `INVALID_INPUT`, so both reached
//! the caller as `GENERAL_ERROR` / "Operation failed" with `recoverable:
//! false` -- telling an agent to give up on a request it could fix by changing
//! one argument -- and the argument at fault was named only in the internal
//! message that sanitizing strips.
//!
//! Every refusal here is `INVALID_INPUT` with the argument's name in
//! `error.details.names`, which survives sanitizing. The message starts with
//! the caller's label (`ironvcs_tag`, `batch commit`) so `suggestions()` can
//! tell the surfaces apart: only MCP has `tools/list`, and advising a batch
//! caller to run it sends them to a method their transport does not have.

use crate::errors::{ErrorDetails, LitError};
use serde_json::Value;

/// The sentence every wrongly typed refusal carries. `suggestions()` keys on
/// it, so it is one constant rather than two literals that can drift.
pub(crate) const WRONG_TYPE_MARKER: &str = "A wrongly typed argument is refused rather than \
     ignored, because ignoring it would run a different operation than the one asked for and \
     report success.";

/// The phrase every missing-argument refusal carries.
pub(crate) const MISSING_MARKER: &str = "is required and was not sent";

/// The label prefix of a batch refusal, e.g. `batch commit: ...`.
pub(crate) const BATCH_LABEL_PREFIX: &str = "batch ";

/// The label prefix of an HTTP body refusal, e.g. `HTTP POST /api/v1/commit: ...`.
pub(crate) const HTTP_LABEL_PREFIX: &str = "HTTP ";

/// Describe a JSON value by type, for an error message an agent can act on.
///
/// The type and never the value: the value is caller data that may be a
/// passphrase pasted into the wrong field, and the error is logged.
pub(crate) fn json_type(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "a boolean",
        Value::Number(_) => "a number",
        Value::String(_) => "a string",
        Value::Array(_) => "an array",
        Value::Object(_) => "an object",
    }
}

fn refusal(message: String, name: &str) -> LitError {
    LitError::invalid_input(message).with_details(ErrorDetails::names([name.to_string()]))
}

/// A value of the wrong JSON type for `name`.
pub(crate) fn wrong_type(label: &str, name: &str, expected: &str, got: &Value) -> LitError {
    refusal(
        format!(
            "{}: `{}` must be {}, but {} was sent. {}",
            label,
            name,
            expected,
            json_type(got),
            WRONG_TYPE_MARKER
        ),
        name,
    )
}

/// A required argument that was absent or null.
pub(crate) fn missing(label: &str, name: &str) -> LitError {
    refusal(format!("{}: `{}` {}.", label, name, MISSING_MARKER), name)
}

/// Read a boolean flag strictly. Absent or null means false.
///
/// `as_bool().unwrap_or(false)` turned the JSON string `"true"` -- which
/// several MCP clients produce, since they stringify everything -- into
/// `false`, so the operation ran differently and reported success.
pub(crate) fn flag(args: &Value, label: &str, name: &str) -> Result<bool, LitError> {
    match args.get(name) {
        None | Some(Value::Null) => Ok(false),
        Some(Value::Bool(b)) => Ok(*b),
        Some(other) => Err(wrong_type(
            label,
            name,
            "a boolean, `true` or `false` without quotes",
            other,
        )),
    }
}

/// Read an optional string strictly. Absent or null means absent.
pub(crate) fn text<'a>(
    args: &'a Value,
    label: &str,
    name: &str,
) -> Result<Option<&'a str>, LitError> {
    match args.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) => Ok(Some(value)),
        Some(other) => Err(wrong_type(label, name, "a string", other)),
    }
}

/// Read a required string, distinguishing absent from wrongly typed.
pub(crate) fn required_text<'a>(
    args: &'a Value,
    label: &str,
    name: &str,
) -> Result<&'a str, LitError> {
    text(args, label, name)?.ok_or_else(|| missing(label, name))
}

/// Read a required array of strings strictly. With `non_empty`, `[]` is
/// refused as well.
pub(crate) fn required_string_list(
    args: &Value,
    label: &str,
    name: &str,
    non_empty: bool,
) -> Result<Vec<String>, LitError> {
    let expected = if non_empty {
        "a non-empty array of strings"
    } else {
        "an array of strings"
    };
    match args.get(name) {
        None | Some(Value::Null) => Err(missing(label, name)),
        Some(Value::Array(items)) => {
            if non_empty && items.is_empty() {
                return Err(wrong_type(label, name, expected, &Value::Array(Vec::new())));
            }
            items
                .iter()
                .map(|item| match item {
                    Value::String(s) => Ok(s.clone()),
                    other => Err(wrong_type(label, name, expected, other)),
                })
                .collect()
        }
        Some(other) => Err(wrong_type(label, name, expected, other)),
    }
}

/// Read an optional array of strings strictly. Absent or null means empty.
pub(crate) fn optional_string_list(
    args: &Value,
    label: &str,
    name: &str,
) -> Result<Vec<String>, LitError> {
    match args.get(name) {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(_) => required_string_list(args, label, name, false),
    }
}

/// Read a non-negative count strictly, falling back only when absent.
pub(crate) fn count(
    args: &Value,
    label: &str,
    name: &str,
    default: usize,
) -> Result<usize, LitError> {
    match args.get(name) {
        None | Some(Value::Null) => Ok(default),
        Some(value) => match value.as_u64() {
            Some(n) => Ok(n as usize),
            None => Err(wrong_type(
                label,
                name,
                "a non-negative whole number",
                value,
            )),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::errors::ErrorCode;
    use serde_json::json;

    fn refusals(label: &str) -> Vec<LitError> {
        vec![
            flag(&json!({"hard": "true"}), label, "hard").unwrap_err(),
            text(&json!({"author": 7}), label, "author").unwrap_err(),
            required_text(&json!({}), label, "message").unwrap_err(),
            required_text(&json!({"message": 1}), label, "message").unwrap_err(),
            count(&json!({"count": "5"}), label, "count", 10).unwrap_err(),
            required_string_list(&json!({}), label, "files", true).unwrap_err(),
            required_string_list(&json!({"files": []}), label, "files", true).unwrap_err(),
            required_string_list(&json!({"files": [1]}), label, "files", false).unwrap_err(),
        ]
    }

    /// The code is what a caller branches on. `GENERAL_ERROR` said
    /// `recoverable: false` for a request that one changed argument fixes.
    #[test]
    fn every_refusal_is_invalid_input_and_names_the_argument() {
        for err in refusals("ironvcs_commit") {
            assert_eq!(err.code(), ErrorCode::InvalidInput, "{err:?}");
            let names = &err.details().expect("no details attached").names;
            assert_eq!(names.len(), 1, "{err:?}");
            assert!(
                err.internal_message().contains(&format!("`{}`", names[0])),
                "details name a different argument than the message: {err:?}"
            );
        }
    }

    /// The batch copy put the value itself into the message, and messages are
    /// logged. A secret pasted into the wrong field must not follow.
    #[test]
    fn a_refusal_names_the_type_and_never_the_value() {
        let err = flag(&json!({"all": "hunter2-secret"}), "batch branch", "all").unwrap_err();
        assert!(!err.internal_message().contains("hunter2"), "{err:?}");
        assert!(
            err.internal_message().contains("a string was sent"),
            "{err:?}"
        );
    }

    #[test]
    fn absent_and_wrongly_typed_read_differently() {
        let absent = required_text(&json!({}), "l", "message").unwrap_err();
        let wrong = required_text(&json!({"message": 1}), "l", "message").unwrap_err();
        assert!(absent.internal_message().contains(MISSING_MARKER));
        assert!(!wrong.internal_message().contains(MISSING_MARKER));
        assert!(wrong.internal_message().contains(WRONG_TYPE_MARKER));
    }

    /// Only MCP has `tools/list`. Each surface's refusals must get advice,
    /// and a batch refusal's advice must not send the caller there.
    #[test]
    fn advice_matches_the_surface_that_refused() {
        for err in refusals("ironvcs_commit") {
            let advice = err.suggestions().join(" ");
            assert!(advice.contains("tools/list"), "{err:?}: {advice}");
        }
        for err in refusals("batch commit") {
            let advice = err.suggestions();
            assert!(!advice.is_empty(), "{err:?}");
            let advice = advice.join(" ");
            assert!(
                !advice.contains("tools/list"),
                "a batch caller was told to use an MCP method: {advice}"
            );
            assert!(advice.contains("batch --dry-run"), "{err:?}: {advice}");
        }
        for err in refusals("HTTP POST /api/v1/commit") {
            let advice = err.suggestions();
            assert!(!advice.is_empty(), "{err:?}");
            let advice = advice.join(" ");
            assert!(
                !advice.contains("tools/list") && !advice.contains("batch --dry-run"),
                "an HTTP caller was given another surface's advice: {advice}"
            );
            assert!(advice.contains("GET /api/v1"), "{err:?}: {advice}");
        }
    }

    #[test]
    fn accepted_values_pass_through() {
        assert!(!flag(&json!({}), "l", "f").unwrap());
        assert!(flag(&json!({"f": true}), "l", "f").unwrap());
        assert_eq!(text(&json!({"a": null}), "l", "a").unwrap(), None);
        assert_eq!(required_text(&json!({"a": "x"}), "l", "a").unwrap(), "x");
        assert_eq!(count(&json!({}), "l", "c", 10).unwrap(), 10);
        assert_eq!(count(&json!({"c": 3}), "l", "c", 10).unwrap(), 3);
        assert!(optional_string_list(&json!({}), "l", "p")
            .unwrap()
            .is_empty());
        assert!(optional_string_list(&json!({"p": "a"}), "l", "p").is_err());
        assert_eq!(
            required_string_list(&json!({"p": []}), "l", "p", false).unwrap(),
            Vec::<String>::new()
        );
        assert_eq!(
            required_string_list(&json!({"p": ["a", "b"]}), "l", "p", true).unwrap(),
            vec!["a", "b"]
        );
    }
}
