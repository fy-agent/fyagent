//! Three-way, native-only comparison. Do not serialize file contents or keys
//! into conflicts. A successful rebase still needs a newly authorized plan.
use serde_json::Value;

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub(crate) enum Conflict {
    Field,
    Delete,
    Type,
    Identity,
    ChangedAgain,
    TooDeep,
}

type IdentityKey = fn(&[&str]) -> Option<&'static str>;

pub(crate) fn recheck(observed: &[u8], before_write: &[u8]) -> Result<(), Conflict> {
    if observed == before_write {
        Ok(())
    } else {
        Err(Conflict::ChangedAgain)
    }
}

pub(crate) fn merge(
    base: &Value,
    current: &Value,
    planned: &Value,
    key: IdentityKey,
) -> Result<Value, Conflict> {
    // Fast paths below compare whole subtrees. Validate all declared
    // identities first, including unchanged, removed and newly added rows.
    for document in [base, current, planned] {
        validate(document, &mut vec![], key)?;
    }
    node(Some(base), Some(current), Some(planned), &mut vec![], key)?.ok_or(Conflict::Delete)
}

fn validate<'a>(
    value: &'a Value,
    path: &mut Vec<&'a str>,
    key: IdentityKey,
) -> Result<(), Conflict> {
    if path.len() > 64 {
        return Err(Conflict::TooDeep);
    }
    if let Some(id) = key(path) {
        let rows = value.as_array().ok_or(Conflict::Type)?;
        index(rows, id)?;
    }
    match value {
        Value::Object(object) => {
            for (name, item) in object {
                path.push(name);
                validate(item, path, key)?;
                path.pop();
            }
        }
        Value::Array(items) => {
            path.push("[]");
            for item in items {
                validate(item, path, key)?
            }
            path.pop();
        }
        _ => {}
    }
    Ok(())
}

fn node<'a>(
    b: Option<&'a Value>,
    c: Option<&'a Value>,
    p: Option<&'a Value>,
    path: &mut Vec<&'a str>,
    key: IdentityKey,
) -> Result<Option<Value>, Conflict> {
    if path.len() > 64 {
        return Err(Conflict::TooDeep);
    }
    if c == p || p == b {
        return Ok(c.cloned());
    }
    if c == b {
        return Ok(p.cloned());
    }
    let (Some(c), Some(p)) = (c, p) else {
        return Err(Conflict::Delete);
    };
    // Two independent creations cannot establish a common ancestor.
    let b = b.ok_or(Conflict::Field)?;
    let value = match (b, c, p) {
        (Value::Object(b), Value::Object(c), Value::Object(p)) => {
            let mut out = serde_json::Map::new();
            for name in c.keys().chain(p.keys().filter(|x| !c.contains_key(*x))) {
                path.push(name);
                let merged = node(b.get(name), c.get(name), p.get(name), path, key)?;
                path.pop();
                if let Some(value) = merged {
                    out.insert(name.clone(), value);
                }
            }
            Value::Object(out)
        }
        (Value::Array(b), Value::Array(c), Value::Array(p)) => {
            let id = key(path).ok_or(Conflict::Identity)?;
            let before = index(b, id)?;
            let now = index(c, id)?;
            let proposed = index(p, id)?;
            let mut out = Vec::new();
            path.push("[]");
            // External ordering is authoritative. Append new requested IDs
            // in request order. A row index is never an identity.
            for name in now
                .order
                .iter()
                .chain(proposed.order.iter().filter(|x| !now.rows.contains_key(*x)))
            {
                let ancestor = before.rows.get(name).copied();
                let actual = now.rows.get(name).copied();
                let desired = proposed.rows.get(name).copied();
                if ancestor.is_none() && actual.is_some() && desired.is_some() && actual != desired
                {
                    return Err(Conflict::Identity);
                }
                if let Some(row) = node(ancestor, actual, desired, path, key)? {
                    out.push(row);
                }
            }
            path.pop();
            Value::Array(out)
        }
        _ if std::mem::discriminant(b) != std::mem::discriminant(c)
            || std::mem::discriminant(b) != std::mem::discriminant(p) =>
        {
            return Err(Conflict::Type)
        }
        _ => return Err(Conflict::Field),
    };
    Ok(Some(value))
}

#[derive(Default)]
struct Index<'a> {
    order: Vec<&'a str>,
    rows: std::collections::BTreeMap<&'a str, &'a Value>,
}
fn index<'a>(values: &'a [Value], key: &str) -> Result<Index<'a>, Conflict> {
    let mut result = Index::default();
    for value in values {
        let id = value
            .get(key)
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty() && s.trim() == *s && !s.contains(char::is_control))
            .ok_or(Conflict::Identity)?;
        if result.rows.insert(id, value).is_some() {
            return Err(Conflict::Identity);
        }
        result.order.push(id);
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn run(b: Value, c: Value, p: Value) -> Result<Value, Conflict> {
        merge(&b, &c, &p, |path| (path == ["models"]).then_some("id"))
    }

    #[test]
    fn preserves_external_edit_and_distinguishes_null_from_absence() {
        let b = json!({"x":{"limit":8,"obsolete":null},"label":"old"});
        let c = json!({"x":{"limit":9,"obsolete":null, "custom":false},"label":"old"});
        let p = json!({"x":{"limit":8,"note":null},"label":"new"});
        assert_eq!(
            run(b, c, p),
            Ok(json!({"x":{"limit":9,"custom":false,"note":null},"label":"new"}))
        );
    }
    #[test]
    fn one_side_only_and_same_change_are_not_conflicts() {
        let b = json!({"a":"old","b":[1]});
        let c = json!({"a":"new","b":[1],"extra":"keep"});
        let p = json!({"a":"new","b":[2]});
        assert_eq!(run(b, c, p), Ok(json!({"a":"new","b":[2],"extra":"keep"})));
    }
    #[test]
    fn arrays_match_domain_ids_in_current_order_not_positions() {
        let b = json!({"models":[{"id":"a","v":1},{"id":"b"}]});
        let c = json!({"models":[{"id":"b"},{"id":"third"},{"id":"a","v":1,"extra":false}]});
        let p = json!({"models":[{"id":"a","v":2},{"id":"b"},{"id":"fourth"}]});
        assert_eq!(
            run(b, c, p),
            Ok(
                json!({"models":[{"id":"b"},{"id":"third"},{"id":"a","v":2,"extra":false},{"id":"fourth"}]})
            )
        );
    }
    #[test]
    fn stops_on_incompatible_edits_without_exposing_either_value() {
        for (b, c, p, e) in [
            (
                json!({"k":1}),
                json!({"k":2}),
                json!({"k":3}),
                Conflict::Field,
            ),
            (
                json!({"k":1}),
                json!({}),
                json!({"k":null}),
                Conflict::Delete,
            ),
            (json!({"k":1}), json!({"k":2}), json!({}), Conflict::Delete),
            (json!({}), json!({"k":2}), json!([]), Conflict::Type),
            (
                json!({}),
                json!({"k":{"v":1}}),
                json!({"k":{"x":2}}),
                Conflict::Field,
            ),
            (
                json!({"k":[1]}),
                json!({"k":[2]}),
                json!({"k":[3]}),
                Conflict::Identity,
            ),
        ] {
            assert_eq!(run(b, c, p), Err(e));
        }
    }
    #[test]
    fn no_guessing_duplicate_unknown_or_colliding_new_identity() {
        for c in [
            json!([{"id":"x"},{"id":"x"}]),
            json!([{"id":" "}]),
            json!([{"other":0}]),
            json!([{"id":"x","a":1}]),
        ] {
            assert_eq!(
                run(
                    json!({"models":[]}),
                    json!({"models":c}),
                    json!({"models":[{"id":"x","b":1}]})
                ),
                Err(Conflict::Identity)
            );
        }
    }
    #[test]
    fn one_sided_and_identical_changes_still_require_unique_model_ids() {
        let b = json!({"models":[{"id":"x"}]});
        let dup = json!({"models":[{"id":"x"},{"id":"x"}]});
        let missing = json!({"models":[{"name":"x"}]});
        for invalid in [dup, missing] {
            assert_eq!(
                run(b.clone(), b.clone(), invalid.clone()),
                Err(Conflict::Identity)
            );
            assert_eq!(
                run(b.clone(), invalid.clone(), invalid.clone()),
                Err(Conflict::Identity)
            );
            assert_eq!(
                run(invalid.clone(), b.clone(), b.clone()),
                Err(Conflict::Identity)
            );
        }
    }
    #[test]
    fn same_semantics_with_a_second_byte_change_still_requires_a_fresh_preview() {
        assert_eq!(recheck(b"{}", b"{ }"), Err(Conflict::ChangedAgain));
        assert_eq!(recheck(b"{}", b"{}"), Ok(()));
    }
}
