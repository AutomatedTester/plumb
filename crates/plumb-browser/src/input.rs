//! Routing input to the frame it is meant for.
//!
//! Firefox runs a cross-origin frame in its own process, and
//! `input.performActions` sent to the top-level context does not reach it:
//! a click aimed inside the frame lands on the top document, and keys typed
//! while a field in the frame has focus go nowhere. Sent to the frame's own
//! browsing context, with points relative to that frame, they arrive. So on
//! Firefox, Plumb sends pointer and wheel input to the innermost frame under
//! the first point the actions aim at, and key input to the innermost frame
//! that holds focus (issue #46). Chrome delivers either way and is left as
//! it is.

use plumb_protocol::tool::ToolResult;
use serde_json::{json, Value};

use crate::{
    bidi::BidiClient,
    browser::{internal, remote_value_to_json},
};

/// The sandbox the routing scripts run in, out of the page's reach.
const SANDBOX: &str = "plumb-input";

/// How many frames deep routing looks before it stops.
const MAX_DEPTH: usize = 16;

/// The frame under a point: its window and where its content box starts,
/// or null if the point is not over a loaded frame.
const FRAME_AT: &str = r#"(x, y) => {
  const el = document.elementFromPoint(x, y);
  if (!el || (el.localName !== "iframe" && el.localName !== "frame") || !el.contentWindow) {
    return null;
  }
  const box = el.getBoundingClientRect();
  const style = getComputedStyle(el);
  return [
    el.contentWindow,
    box.left + el.clientLeft + parseFloat(style.paddingLeft),
    box.top + el.clientTop + parseFloat(style.paddingTop),
  ];
}"#;

/// The frame that holds focus, or null if focus is in this document.
const FOCUSED_FRAME: &str = r#"() => {
  const el = document.activeElement;
  if (!el || (el.localName !== "iframe" && el.localName !== "frame") || !el.contentWindow) {
    return null;
  }
  return [el.contentWindow, 0, 0];
}"#;

/// What decides where a batch of input goes.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Aim {
    /// The frame under this viewport point.
    Point(f64, f64),
    /// The frame that holds focus.
    Focus,
    /// The top-level context.
    Top,
}

/// Pointer and wheel input goes where its first viewport point is; key
/// input goes where focus is; anything else stays at the top.
fn aim(actions: &Value) -> Aim {
    let sources = actions.as_array().map(Vec::as_slice).unwrap_or_default();
    for source in sources {
        if !matches!(source["type"].as_str(), Some("pointer" | "wheel")) {
            continue;
        }
        let steps = source["actions"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        if let Some(point) = steps.iter().find_map(viewport_point) {
            return Aim::Point(point.0, point.1);
        }
    }
    if sources.iter().any(|s| s["type"] == "key") {
        Aim::Focus
    } else {
        Aim::Top
    }
}

/// The viewport point a pointer move or wheel scroll aims at, if it has one.
fn viewport_point(step: &Value) -> Option<(f64, f64)> {
    if !matches!(step["type"].as_str(), Some("pointerMove" | "scroll")) {
        return None;
    }
    if !(step["origin"].is_null() || step["origin"] == "viewport") {
        return None;
    }
    Some((step["x"].as_f64()?, step["y"].as_f64()?))
}

/// Moves every viewport point in `actions` by `-offset`, into the
/// coordinates of a frame whose content box starts at `offset`.
fn shift(actions: &mut Value, (dx, dy): (f64, f64)) {
    let Some(sources) = actions.as_array_mut() else {
        return;
    };
    for source in sources {
        let Some(steps) = source["actions"].as_array_mut() else {
            continue;
        };
        for step in steps {
            if viewport_point(step).is_none() {
                continue;
            }
            let x = step["x"].as_f64().unwrap_or_default() - dx;
            let y = step["y"].as_f64().unwrap_or_default() - dy;
            step["x"] = json!(x);
            step["y"] = json!(y);
        }
    }
}

/// The context `actions` should be sent to, starting from `top`, with
/// their points moved into that context's coordinates.
pub(crate) async fn route(
    bidi: &BidiClient,
    top: &str,
    mut actions: Value,
) -> ToolResult<(String, Value)> {
    let aim = aim(&actions);
    let mut context = top.to_owned();
    let (mut x, mut y) = match aim {
        Aim::Top => return Ok((context, actions)),
        Aim::Point(x, y) => (x, y),
        Aim::Focus => (0.0, 0.0),
    };
    let (mut dx, mut dy) = (0.0, 0.0);
    for _ in 0..MAX_DEPTH {
        let (function, arguments) = match aim {
            Aim::Point(..) => (
                FRAME_AT,
                json!([{"type": "number", "value": x}, {"type": "number", "value": y}]),
            ),
            _ => (FOCUSED_FRAME, json!([])),
        };
        let result = bidi
            .command(
                "script.callFunction",
                json!({
                    "functionDeclaration": function,
                    "arguments": arguments,
                    "target": {"context": context, "sandbox": SANDBOX},
                    "awaitPromise": false,
                }),
            )
            .await?;
        if result["type"] == "exception" {
            return Err(internal(format!(
                "could not find the frame for input: {}",
                result["exceptionDetails"]["text"]
            )));
        }
        let value = &result["result"];
        if value["type"] != "array" {
            break;
        }
        let parts = value["value"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        let [window, left, top] = parts else {
            return Err(internal(format!("bad frame for input: {value}")));
        };
        let Some(child) = window["value"]["context"].as_str() else {
            return Err(internal(format!("bad frame window for input: {window}")));
        };
        let left = remote_value_to_json(left).as_f64().unwrap_or_default();
        let top = remote_value_to_json(top).as_f64().unwrap_or_default();
        context = child.to_owned();
        x -= left;
        y -= top;
        dx += left;
        dy += top;
    }
    shift(&mut actions, (dx, dy));
    Ok((context, actions))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn click(x: f64, y: f64) -> Value {
        json!([{
            "type": "pointer", "id": "mouse",
            "actions": [
                {"type": "pointerMove", "x": x, "y": y},
                {"type": "pointerDown", "button": 0},
                {"type": "pointerUp", "button": 0}
            ]
        }])
    }

    #[test]
    fn a_pointer_aims_at_its_first_viewport_point() {
        assert_eq!(aim(&click(3.0, 4.5)), Aim::Point(3.0, 4.5));
    }

    #[test]
    fn a_wheel_aims_at_where_it_scrolls() {
        let wheel = json!([{
            "type": "wheel", "id": "wheel",
            "actions": [{"type": "scroll", "x": 10, "y": 20, "deltaX": 0, "deltaY": 100}]
        }]);
        assert_eq!(aim(&wheel), Aim::Point(10.0, 20.0));
    }

    #[test]
    fn keys_aim_at_focus() {
        let keys =
            json!([{"type": "key", "id": "k", "actions": [{"type": "keyDown", "value": "a"}]}]);
        assert_eq!(aim(&keys), Aim::Focus);
    }

    #[test]
    fn a_move_from_an_element_or_the_pointer_is_not_a_viewport_point() {
        let moves = json!([{
            "type": "pointer", "id": "mouse",
            "actions": [
                {"type": "pointerMove", "x": 1, "y": 1, "origin": "pointer"},
                {"type": "pointerMove", "x": 1, "y": 1, "origin": {"type": "element"}},
                {"type": "pause", "duration": 0}
            ]
        }]);
        assert_eq!(aim(&moves), Aim::Top);
    }

    #[test]
    fn shifting_moves_only_viewport_points() {
        let mut actions = json!([{
            "type": "pointer", "id": "mouse",
            "actions": [
                {"type": "pointerMove", "x": 50, "y": 60},
                {"type": "pointerMove", "x": 5, "y": 5, "origin": "pointer"},
                {"type": "pointerMove", "x": 70, "y": 80, "origin": "viewport"},
                {"type": "pointerDown", "button": 0}
            ]
        }]);
        shift(&mut actions, (42.0, 52.0));
        let steps = &actions[0]["actions"];
        assert_eq!(
            (steps[0]["x"].clone(), steps[0]["y"].clone()),
            (json!(8.0), json!(8.0))
        );
        assert_eq!(
            (steps[1]["x"].clone(), steps[1]["y"].clone()),
            (json!(5), json!(5))
        );
        assert_eq!(
            (steps[2]["x"].clone(), steps[2]["y"].clone()),
            (json!(28.0), json!(28.0))
        );
        assert_eq!(steps[3], json!({"type": "pointerDown", "button": 0}));
    }
}
