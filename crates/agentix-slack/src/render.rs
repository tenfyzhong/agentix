use agentix_domain::{ActionButton, ActionStyle, ChannelError, OutboundView};
use serde_json::{Value, json};

fn truncate(text: &str, limit: usize) -> String {
    text.chars().take(limit).collect()
}

pub(super) fn header_text(title: &str) -> &str {
    title
        .char_indices()
        .nth(150)
        .map_or(title, |(end, _)| &title[..end])
}

fn escaped_char(character: char, buffer: &mut [u8; 4]) -> &str {
    match character {
        '&' => "&amp;",
        '<' => "&lt;",
        '>' => "&gt;",
        _ => character.encode_utf8(buffer),
    }
}

fn fallback(title: &str, body: &str) -> String {
    let mut result = String::new();
    let mut length = 0;
    for character in title
        .chars()
        .chain(std::iter::once('\n'))
        .chain(body.chars())
    {
        let mut buffer = [0; 4];
        let escaped = escaped_char(character, &mut buffer);
        let count = if character.is_ascii() {
            escaped.len()
        } else {
            1
        };
        if length + count > 4000 {
            break;
        }
        result.push_str(escaped);
        length += count;
    }
    result
}

// Work and temporary allocations stop at the display budget, regardless of the
// input size. Escapes and code delimiters are indivisible across section splits.
fn sections(mut input: &str, budget: usize) -> Vec<String> {
    let mut output = Vec::new();
    let mut fenced = false;
    let mut inline = false;
    while !input.is_empty() && output.len() < budget {
        let mut text = if fenced {
            "```\n".to_owned()
        } else {
            String::new()
        };
        let mut length = text.len();
        while !input.is_empty() && length < 2880 {
            if input.starts_with("```") {
                text.push_str("```");
                length += 3;
                input = &input[3..];
                fenced = !fenced;
            } else if !fenced && !inline && input.starts_with("**") {
                text.push('*');
                length += 1;
                input = &input[2..];
            } else {
                let character = input.chars().next().expect("nonempty input");
                let mut buffer = [0; 4];
                let escaped = escaped_char(character, &mut buffer);
                length += if character.is_ascii() {
                    escaped.len()
                } else {
                    1
                };
                text.push_str(escaped);
                input = &input[character.len_utf8()..];
                if character == '`' && !fenced {
                    inline = !inline;
                }
            }
        }
        if fenced {
            text.push_str("\n```");
        }
        if output.len() + 1 == budget && !input.is_empty() {
            text.push_str("\n… (truncated)");
        }
        output.push(text);
    }
    output
}

/// Render within Slack's 50-block, 3000-character section and button limits.
/// User/model content cannot introduce Slack mention or link control sequences.
pub fn render_view(view: &OutboundView) -> Result<Value, ChannelError> {
    let actions: Vec<_> = view
        .actions
        .iter()
        .filter(|action| !action.disabled)
        .collect();
    if actions.len() > 25
        || actions.iter().any(|button| match &button.url {
            Some(url) => url.is_empty() || url.chars().count() > 3000,
            None => button.token.is_empty() || button.token.chars().count() > 2000,
        })
    {
        return Err(ChannelError::InvalidPayload(
            "Slack supports up to 25 actions with nonempty values of at most 2000 characters or URLs of at most 3000 characters".into(),
        ));
    }
    let title = if view.title.is_empty() {
        "Agentix"
    } else {
        &view.title
    };
    let mut blocks =
        vec![json!({"type":"header","text":{"type":"plain_text","text":header_text(title)}})];
    if let Some(subtitle) = view.subtitle.as_deref().filter(|text| !text.is_empty()) {
        blocks.push(json!({"type":"context","elements":[{"type":"plain_text","text":truncate(subtitle,2000)}]}));
    }
    let mut placed = std::collections::HashSet::new();
    let mut groups = Vec::new();
    if view.sections.is_empty() {
        groups.push((view.body.clone(), Vec::new()));
    } else {
        for section in &view.sections {
            let text = if section.title.is_empty() {
                section.body.clone()
            } else {
                format!("**{}**\n{}", section.title, section.body)
            };
            let buttons: Vec<_> = section
                .action_tokens
                .iter()
                .filter_map(|token| {
                    actions
                        .iter()
                        .enumerate()
                        .find(|(_, action)| &action.token == token)
                        .filter(|(_, action)| placed.insert(action.token.as_str()))
                })
                .collect();
            groups.push((text, buttons));
        }
    }
    let remaining: Vec<_> = actions
        .iter()
        .enumerate()
        .filter(|(_, action)| !placed.contains(action.token.as_str()))
        .collect();
    if !remaining.is_empty() {
        groups.push((String::new(), remaining));
    }
    let minimum = |text: &str, buttons: &Vec<_>| {
        usize::from(!text.is_empty()) + usize::from(!buttons.is_empty())
    };
    let mut reserved: usize = groups
        .iter()
        .map(|(text, buttons)| minimum(text, buttons))
        .sum();
    if blocks.len() + reserved > 50 {
        let mut fallback = view.clone();
        fallback.sections.clear();
        return render_view(&fallback);
    }
    for (text, buttons) in groups {
        reserved -= minimum(&text, &buttons);
        let budget = 50 - blocks.len() - reserved - usize::from(!buttons.is_empty());
        for text in sections(&text, budget) {
            blocks.push(
                json!({"type":"section","text":{"type":"mrkdwn","text":text,"verbatim":true}}),
            );
        }
        if !buttons.is_empty() {
            let elements: Vec<_> = buttons
                .into_iter()
                .map(|(index, button)| render_button(index, button))
                .collect();
            blocks.push(json!({"type":"actions","elements":elements}));
        }
    }
    Ok(
        json!({"text":fallback(title, &view.body),"blocks":blocks,"unfurl_links":false,"unfurl_media":false,"parse":"none"}),
    )
}

fn render_button(index: usize, button: &ActionButton) -> Value {
    let mut element = json!({
        "type": "button",
        "text": {"type": "plain_text", "text": truncate(&button.label, 75)}
    });
    if let Some(url) = &button.url {
        element["action_id"] = json!(format!("agentix_url_{index}"));
        element["url"] = json!(url);
    } else {
        element["action_id"] = json!(format!("agentix_{index}"));
        element["value"] = json!(button.token);
    }
    match button.style {
        ActionStyle::Primary => element["style"] = json!("primary"),
        ActionStyle::Danger => element["style"] = json!("danger"),
        ActionStyle::Default => {}
    }
    element
}
