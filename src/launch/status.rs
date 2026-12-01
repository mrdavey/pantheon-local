use crate::store::launcher::RunSummary;
use std::time::Duration;
use unicode_width::UnicodeWidthStr;

#[derive(Default, PartialEq, Eq)]
pub(super) enum Status {
    #[default]
    Loading,
    Unavailable,
    Ready(Option<RunSummary>),
}

pub(super) async fn fetch(
    client: Option<&reqwest::Client>,
    endpoint: &str,
    token: &str,
    delay: Duration,
) -> Status {
    tokio::time::sleep(delay).await;
    let Some(client) = client else {
        return Status::Unavailable;
    };
    let request = client.get(endpoint).bearer_auth(token);
    if let Ok(response) = request.send().await
        && response.status().is_success()
        && let Ok(run) = response.json().await
    {
        Status::Ready(run)
    } else {
        Status::Unavailable
    }
}

impl Status {
    pub(super) fn lines(&self, columns: usize) -> Vec<String> {
        let run = match self {
            Self::Loading => return vec!["Loading run…".into()],
            Self::Unavailable => return vec!["Run status unavailable".into()],
            Self::Ready(None) => return vec!["No runs yet".into()],
            Self::Ready(Some(run)) => run,
        };
        let state = match run.state.as_str() {
            "planning" => "Planning",
            "checks" => "Preparing checks",
            "working" => "In progress",
            "question" => "Needs an answer",
            "evaluating" => "Checking candidates",
            "repairing" => "Routing a repair",
            "review" => "Ready to review",
            "budget" => "Token target reached",
            "blocked" => "Blocked",
            "landed" => "Landed",
            "stopped" => "Stopped",
            state => state,
        };
        let id: String = run.id.chars().take(6).collect();
        let mut lines = vec![format!("Run {id} · {state}")];
        let count = run.working;
        let agents = format!(
            "{count} {} working",
            if count == 1 { "agent" } else { "agents" }
        );
        let tokens = run.tokens.map_or_else(
            || "—".into(),
            |n| {
                let digits = n.to_string();
                let mut grouped = String::new();
                for (index, digit) in digits.bytes().enumerate() {
                    if index > 0 && (digits.len() - index).is_multiple_of(3) {
                        grouped.push(',');
                    }
                    grouped.push(char::from(digit));
                }
                grouped
            },
        );
        let tokens = format!("Settled tokens {tokens}");
        let metrics = format!("{agents}  ·  {tokens}");
        if metrics.width() <= columns {
            lines.push(metrics);
        } else {
            lines.extend([tokens, agents]);
        }
        lines
    }
}
