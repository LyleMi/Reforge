mod attributes;
mod comments;

pub(super) use attributes::AstWaiverVisitor;
pub(super) use comments::extract_comment_waivers;

use super::has_substantive_text;

enum WaiverCheck {
    NotDirective,
    Reasoned,
    Unreasoned(String),
}

impl WaiverCheck {
    fn from_condition(ok: bool, message: impl FnOnce() -> String) -> Self {
        if ok {
            Self::Reasoned
        } else {
            Self::Unreasoned(message())
        }
    }

    fn is_directive(&self) -> bool {
        !matches!(self, Self::NotDirective)
    }

    fn into_reason(self) -> Option<String> {
        match self {
            Self::Unreasoned(msg) => Some(msg),
            Self::NotDirective | Self::Reasoned => None,
        }
    }
}

fn strip_kw<'a>(text: &'a str, kw: &str, ignore_case: bool) -> Option<&'a str> {
    let prefix = text.get(..kw.len())?;
    let ok = if ignore_case {
        prefix.eq_ignore_ascii_case(kw)
    } else {
        prefix == kw
    };
    let rest = ok.then(|| &text[kw.len()..])?;
    (!rest
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-')))
    .then_some(rest)
}

fn has_substantive_waiver_reason(after: &str) -> bool {
    let cleaned = after
        .trim()
        .trim_start_matches([':', '=', '-', '#', '/', ';', ','])
        .trim();
    has_substantive_text(cleaned, 6, 3, true)
}
