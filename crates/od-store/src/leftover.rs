//! Whether a run ended with work left (#522): the `usage` stop reason and
//! the last plan of its events. Read from the events as a `Value` when a
//! turn ends ([`crate::manage::unfinished`]), and straight from the stored
//! JSON for a row written before `messages.run_incomplete`
//! ([`stored_events_unfinished`]), which reads only those fields: a tool's
//! input (a page's whole text) is skipped, not built.

use serde::de::{Deserialize, Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde_json::Value;

/// What a run's events say so far.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Leftover {
    /// A `usage` event stopped at the token limit.
    stopped_short: bool,
    /// The last plan (`TodoWrite`, `update_plan`) seen: whether it has a
    /// todo not completed.
    open_plan: Option<bool>,
}

impl Leftover {
    /// Work left: a token stop, or an open todo in the last plan.
    pub(crate) fn any(self) -> bool {
        self.stopped_short || self.open_plan == Some(true)
    }

    /// `self`, then the events of `later`.
    fn then(self, later: Self) -> Self {
        Self {
            stopped_short: self.stopped_short || later.stopped_short,
            open_plan: later.open_plan.or(self.open_plan),
        }
    }

    fn see(
        &mut self,
        kind: Option<&str>,
        name: Option<&str>,
        stop: Option<&str>,
        plan: impl FnOnce() -> bool,
    ) {
        if kind == Some("usage") && matches!(stop, Some("max_tokens" | "length")) {
            self.stopped_short = true;
        }
        if kind == Some("tool_use") && matches!(name, Some("TodoWrite" | "update_plan")) {
            self.open_plan = Some(plan());
        }
    }

    /// Of events held as values.
    pub(crate) fn of_values(events: &[Value]) -> Self {
        let mut seen = Self::default();
        for e in events {
            seen.see(
                e["type"].as_str(),
                e["name"].as_str(),
                e["stopReason"].as_str(),
                || {
                    let items = e["input"]["todos"]
                        .as_array()
                        .or_else(|| e["input"]["plan"].as_array());
                    items.is_some_and(|list| {
                        list.iter()
                            .any(|t| t["status"].as_str().is_some_and(|s| s != "completed"))
                    })
                },
            );
        }
        seen
    }

    /// Of one stored chunk of events (a JSON array); `None` when it is not
    /// one, which counts for nothing, as before.
    fn of_json(raw: &str) -> Option<Self> {
        let events: Vec<Loose<Event>> = serde_json::from_str(raw).ok()?;
        let mut seen = Self::default();
        for Loose(e) in events {
            let Some(e) = e else { continue };
            let input = e.input.as_ref();
            seen.see(
                e.kind.as_deref(),
                e.name.as_deref(),
                e.stop_reason.as_deref(),
                || {
                    let items = input.and_then(|i| i.todos.as_ref().or(i.plan.as_ref()));
                    items.is_some_and(|list| {
                        list.iter()
                            .filter_map(|t| t.0.as_ref()?.status.as_deref())
                            .any(|s| s != "completed")
                    })
                },
            );
        }
        Some(seen)
    }
}

/// [`Leftover::any`] of a message's stored chunks in order (`events_json`,
/// then its batches); a chunk that is not a JSON array is skipped.
pub(crate) fn stored_events_unfinished<'a>(chunks: impl IntoIterator<Item = &'a str>) -> bool {
    chunks
        .into_iter()
        .filter_map(Leftover::of_json)
        .fold(Leftover::default(), Leftover::then)
        .any()
}

/// A JSON value read as `T` when it has `T`'s shape, else `None` (skipped
/// unread): what indexing a `Value` and `as_str`/`as_array` give. Keys
/// given twice: the last counts, as in a `Value`.
struct Loose<T>(Option<T>);

/// How a JSON shape becomes a `T`; every other shape is no `T`.
trait Shape<'de>: Sized {
    fn from_string(_: String) -> Option<Self> {
        None
    }
    fn from_seq<A: SeqAccess<'de>>(mut seq: A) -> Result<Option<Self>, A::Error> {
        while seq.next_element::<IgnoredAny>()?.is_some() {}
        Ok(None)
    }
    fn from_map<A: MapAccess<'de>>(mut map: A) -> Result<Option<Self>, A::Error> {
        while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
        Ok(None)
    }
}

impl<'de, T: Shape<'de>> Deserialize<'de> for Loose<T> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V<T>(std::marker::PhantomData<T>);
        impl<'de, T: Shape<'de>> Visitor<'de> for V<T> {
            type Value = Loose<T>;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("any JSON value")
            }
            fn visit_bool<E>(self, _: bool) -> Result<Loose<T>, E> {
                Ok(Loose(None))
            }
            fn visit_i64<E>(self, _: i64) -> Result<Loose<T>, E> {
                Ok(Loose(None))
            }
            fn visit_u64<E>(self, _: u64) -> Result<Loose<T>, E> {
                Ok(Loose(None))
            }
            fn visit_f64<E>(self, _: f64) -> Result<Loose<T>, E> {
                Ok(Loose(None))
            }
            fn visit_unit<E>(self) -> Result<Loose<T>, E> {
                Ok(Loose(None))
            }
            fn visit_str<E>(self, s: &str) -> Result<Loose<T>, E> {
                Ok(Loose(T::from_string(s.to_owned())))
            }
            fn visit_string<E>(self, s: String) -> Result<Loose<T>, E> {
                Ok(Loose(T::from_string(s)))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> Result<Loose<T>, A::Error> {
                T::from_seq(seq).map(Loose)
            }
            fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Loose<T>, A::Error> {
                T::from_map(map).map(Loose)
            }
        }
        d.deserialize_any(V(std::marker::PhantomData))
    }
}

impl<'de> Shape<'de> for String {
    fn from_string(s: String) -> Option<Self> {
        Some(s)
    }
}

impl<'de, T: Shape<'de>> Shape<'de> for Vec<Loose<T>> {
    fn from_seq<A: SeqAccess<'de>>(mut seq: A) -> Result<Option<Self>, A::Error> {
        let mut out = Vec::new();
        while let Some(item) = seq.next_element::<Loose<T>>()? {
            out.push(item);
        }
        Ok(Some(out))
    }
}

/// The fields of an event [`Leftover`] reads.
#[derive(Default)]
struct Event {
    kind: Option<String>,
    name: Option<String>,
    stop_reason: Option<String>,
    input: Option<Input>,
}

#[derive(Default)]
struct Input {
    todos: Option<Vec<Loose<Todo>>>,
    plan: Option<Vec<Loose<Todo>>>,
}

#[derive(Default)]
struct Todo {
    status: Option<String>,
}

/// Reads a JSON object's entries into `T` through `field`, skipping keys it
/// does not take.
fn read_map<'de, A: MapAccess<'de>, T: Default>(
    mut map: A,
    mut field: impl FnMut(&mut T, &str, &mut A) -> Result<bool, A::Error>,
) -> Result<Option<T>, A::Error> {
    let mut out = T::default();
    while let Some(key) = map.next_key::<std::borrow::Cow<'de, str>>()? {
        if !field(&mut out, &key, &mut map)? {
            map.next_value::<IgnoredAny>()?;
        }
    }
    Ok(Some(out))
}

impl<'de> Shape<'de> for Event {
    fn from_map<A: MapAccess<'de>>(map: A) -> Result<Option<Self>, A::Error> {
        read_map(map, |e: &mut Self, key, map| {
            match key {
                "type" => e.kind = map.next_value::<Loose<String>>()?.0,
                "name" => e.name = map.next_value::<Loose<String>>()?.0,
                "stopReason" => e.stop_reason = map.next_value::<Loose<String>>()?.0,
                "input" => e.input = map.next_value::<Loose<Input>>()?.0,
                _ => return Ok(false),
            }
            Ok(true)
        })
    }
}

impl<'de> Shape<'de> for Input {
    fn from_map<A: MapAccess<'de>>(map: A) -> Result<Option<Self>, A::Error> {
        read_map(map, |i: &mut Self, key, map| {
            match key {
                "todos" => i.todos = map.next_value::<Loose<Vec<Loose<Todo>>>>()?.0,
                "plan" => i.plan = map.next_value::<Loose<Vec<Loose<Todo>>>>()?.0,
                _ => return Ok(false),
            }
            Ok(true)
        })
    }
}

impl<'de> Shape<'de> for Todo {
    fn from_map<A: MapAccess<'de>>(map: A) -> Result<Option<Self>, A::Error> {
        read_map(map, |t: &mut Self, key, map| {
            if key != "status" {
                return Ok(false);
            }
            t.status = map.next_value::<Loose<String>>()?.0;
            Ok(true)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    /// A JSON text drawn from the words the reader looks for, in any shape:
    /// fields of the wrong type, entries that are not objects, keys given
    /// twice.
    fn json(depth: u32) -> BoxedStrategy<String> {
        let word = prop_oneof![
            Just("usage"),
            Just("tool_use"),
            Just("TodoWrite"),
            Just("update_plan"),
            Just("max_tokens"),
            Just("length"),
            Just("end_turn"),
            Just("completed"),
            Just("pending"),
            Just("type"),
            Just("x\\\"y"),
        ];
        let leaf = prop_oneof![
            word.prop_map(|w| format!("\"{w}\"")),
            Just("null".to_owned()),
            Just("true".to_owned()),
            Just("-1.5e3".to_owned()),
            Just("18446744073709551615".to_owned()),
        ];
        if depth == 0 {
            return leaf.boxed();
        }
        let key = prop_oneof![
            Just("type"),
            Just("name"),
            Just("stopReason"),
            Just("input"),
            Just("todos"),
            Just("plan"),
            Just("status"),
            Just("content"),
            Just("typ\\u0065"),
        ];
        prop_oneof![
            2 => leaf,
            1 => prop::collection::vec(json(depth - 1), 0..4)
                .prop_map(|items| format!("[{}]", items.join(","))),
            3 => prop::collection::vec((key, json(depth - 1)), 0..6).prop_map(|entries| {
                let entries: Vec<String> =
                    entries.iter().map(|(k, v)| format!("\"{k}\":{v}")).collect();
                format!("{{{}}}", entries.join(","))
            }),
        ]
        .boxed()
    }

    /// A chunk: mostly a list of events, sometimes anything else.
    fn chunk() -> impl Strategy<Value = String> {
        prop_oneof![
            1 => json(4),
            3 => prop::collection::vec(json(3), 0..5)
                .prop_map(|items| format!("[{}]", items.join(","))),
        ]
    }

    /// What reading the chunk as a `Value` gives, as the poll did.
    fn by_value(raw: &str) -> Option<Leftover> {
        match serde_json::from_str(raw) {
            Ok(Value::Array(list)) => Some(Leftover::of_values(&list)),
            _ => None,
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(2000))]

        /// Read for its fields alone, a chunk says what its values say.
        #[test]
        fn a_chunk_read_for_its_fields_says_what_its_values_say(raw in chunk()) {
            prop_assert_eq!(Leftover::of_json(&raw), by_value(&raw), "{}", raw);
        }

        /// Chunks in order: the last plan counts, any token stop counts,
        /// a chunk that is not a list counts for nothing.
        #[test]
        fn chunks_in_order_say_what_their_events_together_say(
            chunks in prop::collection::vec(chunk(), 0..4),
        ) {
            let mut events = Vec::new();
            for raw in &chunks {
                if let Ok(Value::Array(list)) = serde_json::from_str(raw) {
                    events.extend(list);
                }
            }
            prop_assert_eq!(
                stored_events_unfinished(chunks.iter().map(String::as_str)),
                Leftover::of_values(&events).any()
            );
        }
    }

    /// The shapes a run's events take, and the wrong ones.
    #[test]
    fn plans_and_stops_read_from_the_text() {
        let left = |raw: &str| Leftover::of_json(raw).map(Leftover::any);
        let todo = |s: &str| {
            format!(
                r#"{{"type":"tool_use","name":"TodoWrite","input":{{"todos":[{{"status":"{s}"}}]}}}}"#
            )
        };
        assert_eq!(left("[]"), Some(false));
        assert_eq!(left("{}"), None, "not a list");
        assert_eq!(left("[1"), None, "not JSON");
        assert_eq!(left(&format!("[{}]", todo("pending"))), Some(true));
        assert_eq!(
            left(&format!("[{},{}]", todo("pending"), todo("completed"))),
            Some(false)
        );
        assert_eq!(
            left(r#"[{"type":"usage","stopReason":"length"}]"#),
            Some(true)
        );
        assert_eq!(
            left(r#"[{"type":"usage","stopReason":"max_tokens","stopReason":null}]"#),
            Some(false),
            "the last key given twice counts"
        );
        assert_eq!(
            left(
                r#"[{"type":"tool_use","name":"update_plan","input":{"todos":3,"plan":[{"status":"pending"}]}}]"#
            ),
            Some(true),
            "todos not a list: the plan"
        );
        assert_eq!(
            left(
                r#"[{"type":"tool_use","name":"TodoWrite","input":{"todos":[],"plan":[{"status":"pending"}]}}]"#
            ),
            Some(false),
            "an empty todo list is the plan"
        );
        assert_eq!(
            left(r#"[["usage",null,"max_tokens"]]"#),
            Some(false),
            "a list is no event"
        );
    }
}
