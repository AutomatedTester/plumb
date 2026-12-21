//! `plumb gaps`: what a change leaves untested, for people to read.

use plumb_protocol::protocol::{GapFinding, GraphGapsParams, GraphGapsResult, Method};

use crate::client::{command_line, Client, Failure};

pub async fn gaps(client: &mut Client, params: GraphGapsParams) -> Result<u8, Failure> {
    let params = serde_json::to_value(&params).expect("params always serialize");
    let value = client.call(Method::GraphGaps, params).await?;
    let result: GraphGapsResult = serde_json::from_value(value)
        .map_err(|e| Failure::Transport(format!("daemon sent unreadable gaps: {e}")))?;
    print!("{}", report(&result));
    // Gaps are a report, not a verdict: finding some is no failure.
    Ok(0)
}

/// Each list with its findings, and under each the commands that act on it.
pub fn report(result: &GraphGapsResult) -> String {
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
        let Some(found) = found else {
            text += &format!("\n{name}: not worked out\n");
            continue;
        };
        if found.is_empty() {
            text += &format!("\n{name}: none\n");
            continue;
        }
        text += &format!("\n{name}: {about}\n");
        for finding in found {
            text += &format!("  {}\n", finding.line);
            for next in &finding.next {
                text += &format!("    {}", command_line(next.method, next.params.as_ref()));
                if let Some(why) = &next.why {
                    text += &format!("  # {why}");
                }
                text.push('\n');
            }
        }
    }
    for handle in &result.handles {
        let params = serde_json::json!({ "handle": handle });
        text += &format!(
            "\ncut to fit; the rest: {}\n",
            command_line(Method::HandleRead, Some(&params))
        );
    }
    text
}
