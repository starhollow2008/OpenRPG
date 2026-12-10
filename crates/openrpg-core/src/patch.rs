use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::engine::EngineError;

pub fn escape_pointer_segment(value: &str) -> String {
    value.replace('~', "~0").replace('/', "~1")
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum PatchOp {
    Add,
    Remove,
    Replace,
    Increment,
    Decrement,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StatePatch {
    op: PatchOp,
    path: String,
    value: Option<Value>,
    previous: Option<Value>,
}

impl StatePatch {
    pub fn add(path: impl Into<String>, value: Value) -> Self {
        Self {
            op: PatchOp::Add,
            path: path.into(),
            value: Some(value),
            previous: None,
        }
    }

    pub fn replace(path: impl Into<String>, value: Value, previous: Option<Value>) -> Self {
        Self {
            op: PatchOp::Replace,
            path: path.into(),
            value: Some(value),
            previous,
        }
    }

    pub fn remove(path: impl Into<String>, previous: Value) -> Self {
        Self {
            op: PatchOp::Remove,
            path: path.into(),
            value: None,
            previous: Some(previous),
        }
    }

    pub fn increment(path: impl Into<String>, amount: f64, previous: Option<Value>) -> Self {
        Self {
            op: PatchOp::Increment,
            path: path.into(),
            value: Some(Value::from(amount)),
            previous,
        }
    }

    pub fn decrement(path: impl Into<String>, amount: f64, previous: Option<Value>) -> Self {
        Self {
            op: PatchOp::Decrement,
            path: path.into(),
            value: Some(Value::from(amount)),
            previous,
        }
    }

    pub fn op(&self) -> PatchOp {
        self.op.clone()
    }

    pub fn path(&self) -> &str {
        &self.path
    }

    pub fn value(&self) -> Option<&Value> {
        self.value.as_ref()
    }

    pub fn previous(&self) -> Option<&Value> {
        self.previous.as_ref()
    }
}

/// Applies a patch sequence atomically to a JSON-compatible state document.
/// The original document is unchanged if any operation fails.
pub fn apply_patch_sequence(target: &mut Value, patches: &[StatePatch]) -> Result<(), EngineError> {
    let mut candidate = target.clone();
    for patch in patches {
        apply_one(&mut candidate, patch)?;
    }
    *target = candidate;
    Ok(())
}

fn apply_one(target: &mut Value, patch: &StatePatch) -> Result<(), EngineError> {
    let segments = parse_pointer(patch.path())?;
    if segments.is_empty() {
        return apply_root(target, patch);
    }
    let (parent_segments, leaf) = segments.split_at(segments.len() - 1);
    let parent = parent_segments.iter().try_fold(target, |value, segment| {
        descend_mut(value, segment, patch.path())
    })?;
    match parent {
        Value::Object(object) => apply_object(object, &leaf[0], patch),
        Value::Array(array) => apply_array(array, &leaf[0], patch),
        _ => Err(patch_error(
            "PATCH_PATH_INVALID",
            patch.path(),
            "parent path is not a container",
        )),
    }
}

fn apply_root(target: &mut Value, patch: &StatePatch) -> Result<(), EngineError> {
    match patch.op {
        PatchOp::Add | PatchOp::Replace => {
            *target = patch.value.clone().ok_or_else(|| {
                patch_error(
                    "PATCH_VALUE_REQUIRED",
                    patch.path(),
                    "operation requires a value",
                )
            })?;
            Ok(())
        }
        PatchOp::Remove => Err(patch_error(
            "PATCH_ROOT_REMOVE_INVALID",
            patch.path(),
            "the document root cannot be removed",
        )),
        PatchOp::Increment | PatchOp::Decrement => {
            let amount = numeric_value(patch.value.as_ref(), patch.path())?;
            let current = target.as_f64().ok_or_else(|| {
                patch_error(
                    "PATCH_NUMBER_REQUIRED",
                    patch.path(),
                    "target must be numeric",
                )
            })?;
            let next = if patch.op == PatchOp::Increment {
                current + amount
            } else {
                current - amount
            };
            if !next.is_finite() {
                return Err(patch_error(
                    "PATCH_NUMBER_INVALID",
                    patch.path(),
                    "numeric patch result must be finite",
                ));
            }
            *target = Value::from(next);
            Ok(())
        }
    }
}

fn apply_object(
    object: &mut serde_json::Map<String, Value>,
    key: &str,
    patch: &StatePatch,
) -> Result<(), EngineError> {
    match patch.op {
        PatchOp::Add => {
            if object.contains_key(key) {
                return Err(patch_error(
                    "PATCH_TARGET_EXISTS",
                    patch.path(),
                    "add target already exists",
                ));
            }
            object.insert(key.to_owned(), required_value(patch)?);
        }
        PatchOp::Remove => {
            let current = object.get(key).ok_or_else(|| {
                patch_error(
                    "PATCH_TARGET_MISSING",
                    patch.path(),
                    "remove target does not exist",
                )
            })?;
            check_previous(current, patch)?;
            object.remove(key);
        }
        PatchOp::Replace => {
            let current = object.get(key).ok_or_else(|| {
                patch_error(
                    "PATCH_TARGET_MISSING",
                    patch.path(),
                    "replace target does not exist",
                )
            })?;
            check_previous(current, patch)?;
            object.insert(key.to_owned(), required_value(patch)?);
        }
        PatchOp::Increment | PatchOp::Decrement => {
            let current = object.get_mut(key).ok_or_else(|| {
                patch_error(
                    "PATCH_TARGET_MISSING",
                    patch.path(),
                    "numeric target does not exist",
                )
            })?;
            apply_numeric(current, patch)?;
        }
    }
    Ok(())
}

fn apply_array(
    array: &mut Vec<Value>,
    segment: &str,
    patch: &StatePatch,
) -> Result<(), EngineError> {
    if patch.op == PatchOp::Add && segment == "-" {
        array.push(required_value(patch)?);
        return Ok(());
    }
    let index = segment.parse::<usize>().map_err(|_| {
        patch_error(
            "PATCH_INDEX_INVALID",
            patch.path(),
            "array index must be a non-negative integer",
        )
    })?;
    if patch.op == PatchOp::Add {
        if index > array.len() {
            return Err(patch_error(
                "PATCH_INDEX_OUT_OF_RANGE",
                patch.path(),
                "array insertion index is out of range",
            ));
        }
        array.insert(index, required_value(patch)?);
        return Ok(());
    }
    let current = array.get_mut(index).ok_or_else(|| {
        patch_error(
            "PATCH_INDEX_OUT_OF_RANGE",
            patch.path(),
            "array index is out of range",
        )
    })?;
    match patch.op {
        PatchOp::Remove => {
            check_previous(current, patch)?;
            array.remove(index);
        }
        PatchOp::Replace => {
            check_previous(current, patch)?;
            *current = required_value(patch)?;
        }
        PatchOp::Increment | PatchOp::Decrement => apply_numeric(current, patch)?,
        PatchOp::Add => unreachable!(),
    }
    Ok(())
}

fn apply_numeric(current: &mut Value, patch: &StatePatch) -> Result<(), EngineError> {
    check_previous(current, patch)?;
    let base = current.as_f64().ok_or_else(|| {
        patch_error(
            "PATCH_NUMBER_REQUIRED",
            patch.path(),
            "target must be numeric",
        )
    })?;
    let amount = numeric_value(patch.value.as_ref(), patch.path())?;
    let next = if patch.op == PatchOp::Increment {
        base + amount
    } else {
        base - amount
    };
    if !next.is_finite() {
        return Err(patch_error(
            "PATCH_NUMBER_INVALID",
            patch.path(),
            "numeric patch result must be finite",
        ));
    }
    *current = Value::from(next);
    Ok(())
}

fn required_value(patch: &StatePatch) -> Result<Value, EngineError> {
    patch.value.clone().ok_or_else(|| {
        patch_error(
            "PATCH_VALUE_REQUIRED",
            patch.path(),
            "operation requires a value",
        )
    })
}

fn numeric_value(value: Option<&Value>, path: &str) -> Result<f64, EngineError> {
    value
        .and_then(Value::as_f64)
        .filter(|number| number.is_finite())
        .ok_or_else(|| {
            patch_error(
                "PATCH_NUMBER_REQUIRED",
                path,
                "numeric operation requires a finite number",
            )
        })
}

fn check_previous(current: &Value, patch: &StatePatch) -> Result<(), EngineError> {
    if let Some(previous) = &patch.previous
        && current != previous
    {
        return Err(patch_error(
            "PATCH_PRECONDITION_FAILED",
            patch.path(),
            "current value does not match the patch previous value",
        ));
    }
    Ok(())
}

fn descend_mut<'a>(
    value: &'a mut Value,
    segment: &str,
    path: &str,
) -> Result<&'a mut Value, EngineError> {
    match value {
        Value::Object(object) => object
            .get_mut(segment)
            .ok_or_else(|| patch_error("PATCH_PATH_MISSING", path, "parent path does not exist")),
        Value::Array(array) => array
            .get_mut(segment.parse::<usize>().map_err(|_| {
                patch_error(
                    "PATCH_INDEX_INVALID",
                    path,
                    "array path segment must be an integer",
                )
            })?)
            .ok_or_else(|| patch_error("PATCH_PATH_MISSING", path, "parent path does not exist")),
        _ => Err(patch_error(
            "PATCH_PATH_INVALID",
            path,
            "parent path is not a container",
        )),
    }
}

fn parse_pointer(path: &str) -> Result<Vec<String>, EngineError> {
    if path.is_empty() {
        return Ok(Vec::new());
    }
    if !path.starts_with('/') {
        return Err(patch_error(
            "PATCH_POINTER_INVALID",
            path,
            "JSON Pointer must be empty or begin with '/'",
        ));
    }
    path[1..]
        .split('/')
        .map(|segment| {
            let mut decoded = String::new();
            let mut chars = segment.chars();
            while let Some(character) = chars.next() {
                if character == '~' {
                    match chars.next() {
                        Some('0') => decoded.push('~'),
                        Some('1') => decoded.push('/'),
                        _ => {
                            return Err(patch_error(
                                "PATCH_POINTER_INVALID",
                                path,
                                "JSON Pointer contains an invalid escape",
                            ));
                        }
                    }
                } else {
                    decoded.push(character);
                }
            }
            Ok(decoded)
        })
        .collect()
}

fn patch_error(code: &str, path: &str, message: &str) -> EngineError {
    EngineError::validation(code, message).with_path(path.to_owned())
}

#[cfg(test)]
mod tests {
    use super::{StatePatch, apply_patch_sequence, escape_pointer_segment};
    use serde_json::json;

    #[test]
    fn escapes_json_pointer_segments() {
        assert_eq!(escape_pointer_segment("a/b~c"), "a~1b~0c");
    }

    #[test]
    fn applies_patch_sequences_and_numeric_operations() {
        let mut state = json!({"world":{"coins":10},"items":["a","b"]});
        let patches = vec![
            StatePatch::increment("/world/coins", 5.0, Some(json!(10))),
            StatePatch::add("/world/open", json!(true)),
            StatePatch::remove("/items/0", json!("a")),
        ];
        apply_patch_sequence(&mut state, &patches).unwrap();
        assert_eq!(
            state,
            json!({"world":{"coins":15.0,"open":true},"items":["b"]})
        );
    }

    #[test]
    fn failed_patch_sequence_leaves_document_unchanged() {
        let mut state = json!({"world":{"coins":10}});
        let patches = vec![
            StatePatch::replace("/world/coins", json!(20), Some(json!(10))),
            StatePatch::remove("/world/missing", json!(false)),
        ];
        assert_eq!(
            apply_patch_sequence(&mut state, &patches)
                .unwrap_err()
                .code(),
            "PATCH_TARGET_MISSING"
        );
        assert_eq!(state, json!({"world":{"coins":10}}));
    }
}
