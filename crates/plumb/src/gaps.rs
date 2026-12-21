//! `plumb gaps`: what a change leaves untested, for people to read.

use plumb_protocol::protocol::{GapFinding, GraphGapsParams, GraphGapsResult, Method};

use serde_json::Value;

use crate::client::{command_line, quote, Client, Failure};

pub async fn gaps(
    client: &mut Client,
    params: GraphGapsParams,
    daemon: Option<&str>,
) -> Result<u8, Failure> {
    let params = serde_json::to_value(&params).expect("params always serialize");
    let value = client.call(Method::GraphGaps, params.clone()).await?;
    let result: GraphGapsResult = serde_json::from_value(value)
        .map_err(|e| Failure::Transport(format!("daemon sent unreadable gaps: {e}")))?;
    print!("{}", report(&result, &params["lists"], daemon));
    // Gaps are a report, not a verdict: finding some is no failure.
    Ok(0)
}

/// Each list with its findings, and under each the commands that act on it,
/// on `daemon` if the gaps came from one that outlives this command.
/// `asked` is the `lists` param: null, or the names of the lists asked for.
pub fn report(result: &GraphGapsResult, asked: &Value, daemon: Option<&str>) -> String {
    let on = daemon.map_or(String::new(), |url| format!(" --daemon {}", quote(url)));
    // The daemon empties the lists after the one it cuts.
    let cut = !result.handles.is_empty();
    let base = result.base.get(..12).unwrap_or(&result.base);
    let mut text = format!("changes since {base}\n");
    let lists: [(&str, &str, &Option<Vec<GapFinding>>); 4] = [
        ("run", "tests the change reaches", &result.run),
        (
            "unexercised",
            "new elements no test acts on",
            &result.unexercised,
        ),
        (
            "unverified",
            "changed code no test would notice breaking",
            &result.unverified,
        ),
        (
            "blocked",
            "tests an earlier failure kept from running",
            &result.blocked,
        ),
    ];
    for (name, about, found) in lists {
        if asked
            .as_array()
            .is_some_and(|a| a.iter().all(|l| l != name))
        {
            continue;
        }
        let Some(found) = found else {
            text += &format!("\n{name}: not worked out\n");
            continue;
        };
        if found.is_empty() {
            let none = if cut {
                "none shown, as the reply was cut"
            } else {
                "none"
            };
            text += &format!("\n{name}: {none}\n");
            continue;
        }
        text += &format!("\n{name}: {about}\n");
        for finding in found {
            text += &format!("  {}\n", finding.line);
            for next in &finding.next {
                let command = command_line(next.method, next.params.as_ref());
                text += &format!("    {command}{on}");
                if let Some(why) = &next.why {
                    text += &format!("  # {why}");
                }
                text.push('\n');
            }
        }
    }
    if cut {
        text += "\nThe reply was cut to fit. For all of it, ask again with a larger --max-bytes.\n";
    }
    text
}
