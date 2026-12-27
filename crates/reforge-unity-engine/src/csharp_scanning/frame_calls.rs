use crate::Scan;

use super::{is_ident_continue, is_ident_start, is_return_type_token, skip_ws};

pub(super) fn record_expensive_frame_calls(scan: &mut Scan, path: &str, sanitized: &str) {
    let chars: Vec<char> = sanitized.chars().collect();
    let mut scanner = FrameScanner::default();
    let mut i = 0;

    while i < chars.len() {
        i = scanner.step(&chars, i, scan, path);
    }
}

impl FrameScanner {
    fn step(&mut self, chars: &[char], i: usize, scan: &mut Scan, path: &str) -> usize {
        let c = chars[i];
        if c == '\n' {
            self.line += 1;
            return i + 1;
        }
        if c.is_whitespace() {
            return i + 1;
        }
        if c == '=' && chars.get(i + 1) == Some(&'>') {
            self.on_arrow();
            return i + 2;
        }
        if is_ident_start(c) {
            return self.on_ident(chars, i, scan, path);
        }
        self.on_symbol(c);
        i + 1
    }
}

struct FrameScanner {
    line: usize,
    brace_depth: usize,
    paren_depth: usize,
    pending_frame_block: bool,
    pending_frame_expr: bool,
    frame_block_depth: Option<usize>,
    frame_expr_depth: Option<(usize, usize)>,
    prev_ident: Option<String>,
    prev_was_dot: bool,
    prev_before_dot: Option<String>,
    last_flagged_line: usize,
}

impl Default for FrameScanner {
    fn default() -> Self {
        Self {
            line: 1,
            brace_depth: 0,
            paren_depth: 0,
            pending_frame_block: false,
            pending_frame_expr: false,
            frame_block_depth: None,
            frame_expr_depth: None,
            prev_ident: None,
            prev_was_dot: false,
            prev_before_dot: None,
            last_flagged_line: 0,
        }
    }
}

impl FrameScanner {
    fn in_frame(&self) -> bool {
        self.frame_block_depth.is_some() || self.frame_expr_depth.is_some()
    }

    fn reset_prev(&mut self) {
        self.prev_ident = None;
        self.prev_was_dot = false;
        self.prev_before_dot = None;
    }

    fn on_arrow(&mut self) {
        if self.pending_frame_expr {
            self.pending_frame_expr = false;
            self.frame_expr_depth = Some((self.brace_depth, self.paren_depth));
        }
        self.reset_prev();
    }

    fn on_symbol(&mut self, c: char) {
        match c {
            '{' => {
                if self.pending_frame_block {
                    self.pending_frame_block = false;
                    self.frame_block_depth = Some(self.brace_depth);
                }
                self.brace_depth += 1;
                self.reset_prev();
            }
            '}' => {
                self.brace_depth = self.brace_depth.saturating_sub(1);
                if self.frame_block_depth == Some(self.brace_depth) {
                    self.frame_block_depth = None;
                }
                self.reset_prev();
            }
            '(' => {
                self.paren_depth += 1;
                self.reset_prev();
            }
            ')' => {
                self.paren_depth = self.paren_depth.saturating_sub(1);
                self.reset_prev();
            }
            ';' => {
                self.pending_frame_block = false;
                self.pending_frame_expr = false;
                if self.frame_expr_depth == Some((self.brace_depth, self.paren_depth)) {
                    self.frame_expr_depth = None;
                }
                self.reset_prev();
            }
            '.' => {
                self.prev_was_dot = true;
                self.prev_before_dot = self.prev_ident.take();
            }
            _ => self.reset_prev(),
        }
    }

    fn on_ident(&mut self, chars: &[char], start: usize, scan: &mut Scan, path: &str) -> usize {
        let mut end = start;
        while end < chars.len() && is_ident_continue(chars[end]) {
            end += 1;
        }
        let ident: String = chars[start..end].iter().collect();
        if !self.in_frame() {
            self.check_frame_header(&ident, chars, end);
        } else if self.line != self.last_flagged_line
            && is_expensive_call_token(&ident, self.prev_was_dot, self.prev_before_dot.as_deref())
        {
            self.last_flagged_line = self.line;
            scan.push_at(
                "expensive_frame_call",
                path,
                self.line,
                "Unity frame-loop path performs a repeated object or resource lookup",
            );
        }
        self.prev_ident = Some(ident);
        self.prev_was_dot = false;
        self.prev_before_dot = None;
        end
    }

    fn check_frame_header(&mut self, ident: &str, chars: &[char], after_ident: usize) {
        if self.prev_was_dot
            || !matches!(ident, "Update" | "FixedUpdate" | "LateUpdate")
            || !self.prev_ident.as_deref().is_some_and(is_return_type_token)
        {
            return;
        }
        let lparen = skip_ws(chars, after_ident);
        if chars.get(lparen) != Some(&'(') {
            return;
        }
        let rparen = skip_ws(chars, lparen + 1);
        if chars.get(rparen) != Some(&')') {
            return;
        }
        let body = skip_ws(chars, rparen + 1);
        if chars.get(body) == Some(&'{') {
            self.pending_frame_block = true;
        } else if chars.get(body) == Some(&'=') && chars.get(body + 1) == Some(&'>') {
            self.pending_frame_expr = true;
        }
    }
}

fn is_expensive_call_token(ident: &str, after_dot: bool, receiver: Option<&str>) -> bool {
    if ident.starts_with("GetComponent")
        || matches!(
            ident,
            "FindObjectOfType"
                | "FindFirstObjectByType"
                | "FindAnyObjectByType"
                | "FindObjectsOfType"
        )
    {
        return true;
    }
    after_dot
        && ((receiver == Some("GameObject") && ident.starts_with("Find"))
            || (receiver == Some("Resources") && ident.starts_with("Load")))
}
