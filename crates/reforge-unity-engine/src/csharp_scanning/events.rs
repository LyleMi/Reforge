use std::collections::BTreeSet;

use crate::Scan;

use super::{
    is_control_keyword, is_ident_continue, is_ident_start, is_return_type_token, skip_balanced,
    skip_ws,
};

pub(super) fn record_subscription_balance(scan: &mut Scan, path: &str, sanitized: &str) {
    let declared_methods = collect_declared_methods(sanitized);
    let declared_events = collect_declared_events(sanitized);
    let (subscriptions, unsubscriptions) =
        count_event_subscriptions(sanitized, &declared_methods, &declared_events);
    if subscriptions > unsubscriptions {
        scan.push_metric(
            "unbalanced_event_subscription",
            path,
            format!(
                "Unity type has {subscriptions} subscriptions but {unsubscriptions} unsubscriptions"
            ),
            (subscriptions, unsubscriptions.max(1)),
        );
    }
}

fn collect_declared_methods(sanitized: &str) -> BTreeSet<String> {
    let mut methods = BTreeSet::new();
    let chars: Vec<char> = sanitized.chars().collect();
    let mut i = 0;
    let mut prev_ident: Option<String> = None;

    while i < chars.len() {
        i = step_declared_method(&chars, i, &mut prev_ident, &mut methods);
    }
    methods
}

fn step_declared_method(
    chars: &[char],
    i: usize,
    prev_ident: &mut Option<String>,
    methods: &mut BTreeSet<String>,
) -> usize {
    let c = chars[i];
    if is_ident_start(c) {
        let mut end = i;
        while end < chars.len() && is_ident_continue(chars[end]) {
            end += 1;
        }
        let ident: String = chars[i..end].iter().collect();
        if prev_ident.as_deref().is_some_and(is_return_type_token)
            && !is_control_keyword(&ident)
            && has_method_body_after(chars, end)
        {
            methods.insert(ident.clone());
        }
        *prev_ident = Some(ident);
        return end;
    }
    if c.is_whitespace() {
        return i + 1;
    }
    if matches!(c, '>' | ']' | '?') {
        prev_ident.get_or_insert_with(|| "type".into());
    } else {
        *prev_ident = None;
    }
    i + 1
}

fn has_method_body_after(chars: &[char], after_ident: usize) -> bool {
    let mut j = skip_ws(chars, after_ident);
    if chars.get(j) == Some(&'<') {
        j = skip_ws(chars, skip_balanced(chars, j, '<', '>'));
    }
    if chars.get(j) != Some(&'(') {
        return false;
    }
    let after_params = skip_ws(chars, skip_balanced(chars, j, '(', ')'));
    chars.get(after_params) == Some(&'{')
        || (chars.get(after_params) == Some(&'=') && chars.get(after_params + 1) == Some(&'>'))
}

fn collect_declared_events(sanitized: &str) -> BTreeSet<String> {
    let mut events = BTreeSet::new();
    for line in sanitized.lines().map(str::trim) {
        if !looks_like_event_declaration(line) {
            continue;
        }
        let head = line.split([';', '=', '{']).next().unwrap_or("").trim_end();
        if let Some(name) = head.split_whitespace().last()
            && is_valid_ident(name)
        {
            events.insert(name.to_owned());
        }
    }
    events
}

fn looks_like_event_declaration(line: &str) -> bool {
    line.contains(" event ")
        || line.starts_with("event ")
        || line.contains("Action<")
        || line.contains("Action ")
        || line.contains("UnityAction")
        || line.contains("EventHandler")
}

fn is_valid_ident(value: &str) -> bool {
    !value.is_empty()
        && value.chars().next().is_some_and(is_ident_start)
        && value.chars().all(is_ident_continue)
}

fn count_event_subscriptions(
    sanitized: &str,
    declared_methods: &BTreeSet<String>,
    declared_events: &BTreeSet<String>,
) -> (usize, usize) {
    let chars: Vec<char> = sanitized.chars().collect();
    let mut subscriptions = 0;
    let mut unsubscriptions = 0;
    let mut i = 0;

    while i + 1 < chars.len() {
        let is_add = chars[i] == '+' && chars[i + 1] == '=';
        let is_sub = chars[i] == '-' && chars[i + 1] == '=';
        if !is_add && !is_sub {
            i += 1;
            continue;
        }
        let lhs = extract_lhs(&chars, i);
        let rhs = extract_rhs(&chars, i + 2);
        if is_event_subscription_op(&lhs, &rhs, declared_methods, declared_events) {
            subscriptions += usize::from(is_add);
            unsubscriptions += usize::from(is_sub);
        }
        i += 2;
    }

    (subscriptions, unsubscriptions)
}

fn extract_lhs(chars: &[char], op_pos: usize) -> String {
    let mut start = op_pos;
    while start > 0 {
        let prev = chars[start - 1];
        if matches!(prev, ';' | '{' | '}' | '(' | ',' | '?' | ':')
            || (prev == '>' && start >= 2 && chars[start - 2] == '=')
        {
            break;
        }
        start -= 1;
    }
    chars[start..op_pos]
        .iter()
        .collect::<String>()
        .trim()
        .to_owned()
}

fn extract_rhs(chars: &[char], after_op: usize) -> String {
    let mut end = after_op;
    let mut brace_depth: usize = 0;
    let mut paren_depth: usize = 0;
    while end < chars.len() {
        match chars[end] {
            '{' => brace_depth += 1,
            '}' if brace_depth == 0 => break,
            '}' => brace_depth -= 1,
            '(' => paren_depth += 1,
            ')' if paren_depth == 0 => break,
            ')' => paren_depth -= 1,
            ';' if brace_depth == 0 && paren_depth == 0 => break,
            _ => {}
        }
        end += 1;
    }
    chars[after_op..end]
        .iter()
        .collect::<String>()
        .trim()
        .to_owned()
}

fn is_event_subscription_op(
    lhs: &str,
    rhs: &str,
    declared_methods: &BTreeSet<String>,
    declared_events: &BTreeSet<String>,
) -> bool {
    let Some(lhs_member) = trailing_identifier(lhs) else {
        return false;
    };
    let rhs = rhs.trim();
    if is_literal_or_unary_rhs(rhs) {
        return false;
    }
    if is_lambda_or_delegate_rhs(rhs) {
        return true;
    }
    if let Some(is_delegate) = check_new_delegate_rhs(rhs) {
        return is_delegate;
    }
    if !is_simple_member_expr(rhs) {
        return false;
    }
    let root_ident = rhs.split('.').next().unwrap_or("").trim();
    if is_non_delegate_value_root(root_ident) {
        return false;
    }
    let Some(rhs_member) = member_name_without_generics(rhs) else {
        return false;
    };
    declared_methods.contains(rhs_member)
        || declared_events.contains(lhs_member)
        || looks_like_event_target(lhs, lhs_member)
        || looks_like_handler_name(rhs_member)
}

fn is_literal_or_unary_rhs(rhs: &str) -> bool {
    let Some(first) = rhs.chars().next() else {
        return true;
    };
    first.is_ascii_digit()
        || matches!(first, '"' | '\'' | '+' | '-')
        || (first == '.' && rhs.chars().nth(1).is_some_and(|c| c.is_ascii_digit()))
}

fn is_lambda_or_delegate_rhs(rhs: &str) -> bool {
    if rhs.contains("=>") {
        return true;
    }
    rhs.strip_prefix("delegate").is_some_and(|after| {
        after
            .chars()
            .next()
            .is_some_and(|c| c.is_whitespace() || matches!(c, '(' | '{'))
    })
}

fn check_new_delegate_rhs(rhs: &str) -> Option<bool> {
    let after_new = rhs.strip_prefix("new")?;
    if !after_new.chars().next().is_some_and(char::is_whitespace) {
        return None;
    }
    let type_head = after_new
        .trim_start()
        .split(['(', '<'])
        .next()
        .unwrap_or("")
        .trim();
    let type_name = type_head.rsplit('.').next().unwrap_or(type_head);
    Some(is_delegate_type_name(type_name))
}

fn trailing_identifier(expr: &str) -> Option<&str> {
    let trimmed = expr.trim_end();
    let last_segment = trimmed.rsplit(['.', ' ']).next()?;
    let ident = last_segment.trim_start_matches('?');
    (is_valid_ident(ident) && !is_control_keyword(ident)).then_some(ident)
}

fn is_simple_member_expr(expr: &str) -> bool {
    let mut angle_depth: usize = 0;
    for c in expr.chars() {
        match c {
            '<' => angle_depth += 1,
            '>' if angle_depth == 0 => return false,
            '>' => angle_depth -= 1,
            ',' | ' ' | '\t' if angle_depth > 0 => {}
            '.' => {}
            c if is_ident_continue(c) => {}
            _ => return false,
        }
    }
    angle_depth == 0
}

fn member_name_without_generics(expr: &str) -> Option<&str> {
    let without_generics = expr.split('<').next().unwrap_or(expr);
    let last = without_generics.rsplit('.').next()?;
    (!last.is_empty() && last.chars().next().is_some_and(is_ident_start)).then_some(last)
}

fn is_delegate_type_name(name: &str) -> bool {
    matches!(
        name,
        "Action" | "Func" | "EventHandler" | "UnityAction" | "Predicate" | "Comparison"
    ) || name.ends_with("Handler")
        || name.ends_with("Callback")
        || name.ends_with("Delegate")
        || name.ends_with("Action")
        || name.ends_with("Listener")
        || name.ends_with("EventHandler")
}

fn is_non_delegate_value_root(root: &str) -> bool {
    matches!(
        root,
        "Time"
            | "Vector2"
            | "Vector3"
            | "Vector4"
            | "Vector2Int"
            | "Vector3Int"
            | "Quaternion"
            | "Color"
            | "Color32"
            | "Mathf"
            | "Math"
            | "Matrix4x4"
            | "Bounds"
            | "Rect"
            | "Input"
            | "Screen"
            | "Physics"
            | "Physics2D"
            | "Int32"
            | "Single"
            | "Double"
            | "Decimal"
            | "String"
            | "int"
            | "uint"
            | "long"
            | "ulong"
            | "short"
            | "ushort"
            | "byte"
            | "sbyte"
            | "float"
            | "double"
            | "decimal"
            | "string"
            | "char"
            | "bool"
    )
}

fn looks_like_event_target(lhs: &str, member: &str) -> bool {
    let trimmed_member = member.trim_start_matches('_');
    if [
        "SceneManager.",
        "Application.",
        "EditorApplication.",
        "RenderPipelineManager.",
        "InputSystem.",
    ]
    .iter()
    .any(|prefix| lhs.contains(prefix))
    {
        return true;
    }
    if (trimmed_member.starts_with("On") || trimmed_member.starts_with("on"))
        && trimmed_member
            .chars()
            .nth(2)
            .is_some_and(|c| c.is_ascii_uppercase())
    {
        return true;
    }
    let lower = trimmed_member.to_ascii_lowercase();
    [
        "event", "changed", "clicked", "completed", "finished", "triggered", "loaded", "unloaded",
        "destroyed", "started", "stopped", "performed", "canceled", "cancelled", "updated",
        "received", "closed", "opened", "pressed", "released", "entered", "exited", "ended",
        "callback", "handler", "action", "delegate", "listener", "signal", "hook", "fired", "tick",
        "notify", "ready", "failed", "succeeded",
    ]
    .iter()
    .any(|suffix| lower.ends_with(suffix))
}

fn looks_like_handler_name(name: &str) -> bool {
    let trimmed = name.trim_start_matches('_');
    let starts_on_or_handle = (trimmed.starts_with("On")
        && trimmed.chars().nth(2).is_some_and(|c| c.is_ascii_uppercase()))
        || (trimmed.starts_with("Handle")
            && trimmed.chars().nth(6).is_some_and(|c| c.is_ascii_uppercase()));
    starts_on_or_handle
        || trimmed.ends_with("Handler")
        || trimmed.ends_with("Callback")
        || trimmed.ends_with("Listener")
        || trimmed.ends_with("Delegate")
}
