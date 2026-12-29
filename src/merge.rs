//! Makes one session of two that started from the same one.

use serde_json::{Map, Value};

/// Who is signed in: the account and the fingerprint of its password.
pub(crate) const AUTH: &str = "_auth";

/// Names the values that are there for one more request, below `old`, as the framework stores a session.
const FLASH: &str = "_flash";

/// Holds what Inertia leaves for the next page, each below a name of its own, such as `flash_data` and `errors`.
const INERTIA: &str = "inertia";

type Attributes = Map<String, Value>;

/// The session `stored` holds by now with what this request changed, which made `mine` of `read`.
///
/// Values are taken whole, by their name at the top of the session: who is signed in comes from one of the two and is
/// never put together from both. What Inertia leaves for the next page has names of its own.
///
/// Signing out ends the session, in either order. When it kept its ID, what the other request stored is not for whoever
/// signs in next.
pub(crate) fn merge(read: &Attributes, stored: &Attributes, mine: &Attributes) -> Attributes {
    if is_signed_in(read)
        && let Some(signed_out) = [mine, stored].into_iter().find(|session| !is_signed_in(session))
    {
        return signed_out.clone();
    }

    let mut merged = merge_values(read, stored, mine);

    if merged.contains_key(INERTIA) {
        let [read, stored, mine] = [read, stored, mine].map(|session| below(session, INERTIA));
        merged.insert(INERTIA.to_owned(), merge_values(&read, &stored, &mine).into());
    }

    let flashed = flashed(&merged, [stored, mine]);
    if let Some(Value::Object(flash)) = merged.get_mut(FLASH) {
        flash.insert("old".to_owned(), flashed);
    }

    merged
}

/// Whether an account is signed in. Signing out of the only guard by its name leaves an empty value.
fn is_signed_in(session: &Attributes) -> bool {
    session
        .get(AUTH)
        .is_some_and(|auth| auth.as_object().is_none_or(|guards| !guards.is_empty()))
}

/// Where both changed the same value, this request's counts, being the later one. A value this request took away stays
/// when it is not the one it read anymore: a message stored after this request showed the one before is still to be
/// shown.
fn merge_values(read: &Attributes, stored: &Attributes, mine: &Attributes) -> Attributes {
    let mut merged = stored.clone();

    for (name, value) in mine {
        if read.get(name) != Some(value) {
            merged.insert(name.clone(), value.clone());
        }
    }
    for (name, value) in read {
        if !mine.contains_key(name) && stored.get(name) == Some(value) {
            merged.remove(name);
        }
    }

    merged
}

fn below(session: &Attributes, name: &str) -> Attributes {
    session
        .get(name)
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default()
}

/// The names of the values in `merged` that the session they came from had for one more request.
fn flashed(merged: &Attributes, sessions: [&Attributes; 2]) -> Value {
    let mut names: Vec<&Value> = Vec::new();
    for session in sessions {
        let listed = session.get(FLASH).and_then(|flash| flash["old"].as_array());
        for name in listed.into_iter().flatten() {
            let value = value_at(merged, name);
            if value.is_some() && value == value_at(session, name) && !names.contains(&name) {
                names.push(name);
            }
        }
    }

    names.into_iter().cloned().collect()
}

/// The value a flashed name such as `status` or `form.status` stands for.
fn value_at<'a>(session: &'a Attributes, name: &Value) -> Option<&'a Value> {
    let mut segments = name.as_str()?.split('.');
    let first = session.get(segments.next()?)?;

    segments.try_fold(first, |value, segment| match value {
        Value::Array(items) => items.get(segment.parse::<usize>().ok()?),
        value => value.get(segment),
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn session(value: Value) -> Attributes {
        match value {
            Value::Object(attributes) => attributes,
            other => panic!("{other} is no session"),
        }
    }

    fn merged(read: Value, stored: Value, mine: Value) -> Value {
        Value::Object(merge(&session(read), &session(stored), &session(mine)))
    }

    #[test]
    fn changes_of_different_values_are_both_kept() {
        let read = json!({ "a": 1, "b": 1, "c": 1, "d": 1 });
        let stored = json!({ "a": 2, "b": 1, "d": 1, "theirs": 1 });
        let mine = json!({ "a": 1, "b": 2, "c": 1, "mine": 1 });

        assert_eq!(
            merged(read, stored, mine),
            json!({ "a": 2, "b": 2, "theirs": 1, "mine": 1 })
        );
    }

    #[test]
    fn the_later_of_two_changes_of_one_value_counts() {
        assert_eq!(
            merged(json!({ "a": 1 }), json!({ "a": 2 }), json!({ "a": 3 })),
            json!({ "a": 3 })
        );
        assert_eq!(
            merged(json!({ "a": 1 }), json!({}), json!({ "a": 3 })),
            json!({ "a": 3 })
        );
    }

    #[test]
    fn taking_a_value_away_leaves_a_newer_one() {
        assert_eq!(
            merged(json!({ "a": 1 }), json!({ "a": 2 }), json!({})),
            json!({ "a": 2 })
        );
    }

    #[test]
    fn who_is_signed_in_comes_whole_from_one_request() {
        let before = json!({ "_auth": { "web": { "id": 7, "password": "old" } } });
        let theirs = json!({ "_auth": { "web": { "id": 7, "password": "new" } } });
        let mine = json!({ "_auth": { "web": { "id": 8, "password": "old" } } });

        assert_eq!(merged(before.clone(), theirs.clone(), before.clone()), theirs);
        assert_eq!(merged(before, theirs, mine.clone()), mine);
    }

    #[test]
    fn signing_out_counts_over_a_change_of_who_is_signed_in() {
        let signed_in = |id| json!({ "_auth": { "web": { "id": id } } });

        assert_eq!(merged(signed_in(7), signed_in(8), json!({})), json!({}));
        assert_eq!(merged(signed_in(7), json!({}), signed_in(7)), json!({}));
        assert_eq!(merged(signed_in(7), json!({}), signed_in(8)), json!({}));
        assert_eq!(merged(json!({}), json!({}), signed_in(8)), signed_in(8));
    }

    #[test]
    fn signing_out_leaves_nothing_of_the_other_request() {
        let read = json!({ "_auth": { "web": { "id": 7 } }, "cart": 1 });
        let changed = json!({ "_auth": { "web": { "id": 7 } }, "cart": 2, "secret": "a" });

        for signed_out in [json!({}), json!({ "theme": "dark" }), json!({ "_auth": {} })] {
            assert_eq!(merged(read.clone(), changed.clone(), signed_out.clone()), signed_out);
            assert_eq!(merged(read.clone(), signed_out.clone(), changed.clone()), signed_out);
        }
    }

    fn flashing(message: &str) -> Value {
        json!({ "message": message, "_flash": { "old": ["message"], "new": [] } })
    }

    #[test]
    fn a_message_is_listed_once_whichever_request_left_it() {
        let nothing = json!({ "_flash": { "old": [], "new": [] } });
        let mine = json!({ "note": "b", "_flash": { "old": ["note"], "new": [] } });

        assert_eq!(
            merged(nothing.clone(), flashing("a"), mine),
            json!({ "message": "a", "note": "b", "_flash": { "old": ["message", "note"], "new": [] } })
        );
        assert_eq!(
            merged(nothing.clone(), flashing("a"), flashing("b")),
            flashing("b"),
            "two messages of one name"
        );
        assert_eq!(merged(nothing.clone(), nothing.clone(), flashing("b")), flashing("b"));
    }

    #[test]
    fn a_shown_message_is_gone_and_a_newer_one_is_shown_next() {
        let shown = json!({ "_flash": { "old": [], "new": [] } });

        assert_eq!(merged(flashing("a"), flashing("a"), shown.clone()), shown);
        assert_eq!(merged(flashing("a"), flashing("b"), shown.clone()), flashing("b"));
        assert_eq!(merged(flashing("a"), shown.clone(), flashing("b")), flashing("b"));
        assert_eq!(merged(flashing("a"), shown.clone(), flashing("a")), shown);
    }

    #[test]
    fn what_inertia_leaves_for_the_next_page_is_merged_by_its_own_names() {
        let message = |text| json!({ "inertia": { "flash_data": { "toast": text } } });
        let errors = json!({ "inertia": { "errors": { "name": "Required" } } });
        let shown = json!({ "inertia": {} });

        assert_eq!(merged(message("a"), message("b"), shown.clone()), message("b"));
        assert_eq!(merged(message("a"), message("a"), shown.clone()), shown);
        assert_eq!(merged(message("a"), json!({}), shown.clone()), shown);
        assert_eq!(
            merged(json!({}), message("a"), errors),
            json!({ "inertia": { "flash_data": { "toast": "a" }, "errors": { "name": "Required" } } })
        );
    }

    #[test]
    fn a_message_with_a_dotted_name_stays_listed() {
        let nothing = json!({ "_flash": { "old": [], "new": [] } });
        let mine = json!({ "other": 1, "_flash": { "old": [], "new": [] } });
        let stored = json!({ "form": { "status": "a" }, "_flash": { "old": ["form.status"], "new": [] } });

        assert_eq!(
            merged(nothing, stored, mine),
            json!({ "form": { "status": "a" }, "other": 1, "_flash": { "old": ["form.status"], "new": [] } })
        );
    }
}
