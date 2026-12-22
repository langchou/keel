//! Zero-regex, single-pass, Markdown-fence-aware sanitizer for assistant output.
//!
//! Guards against two classes of anomalous engine/LLM output leaks:
//! 1. **Synthetic next-turn / prompt-echo XML envelopes** emitted by AGY or other ACP engines:
//!    - Optional leading bare `user` role line followed by `<USER_REQUEST>...</USER_REQUEST>`
//!    - `<ADDITIONAL_METADATA>...</ADDITIONAL_METADATA>`
//!    - `<USER_SETTINGS_CHANGE>...</USER_SETTINGS_CHANGE>`
//!    - Orphan standalone or end-of-line closing/opening wrapper tags outside code spans/fences.
//! 2. **Raw Keel internal wake & bot-context payloads** echoed without XML wrappers:
//!    - `[Keel Bot Standalone Conversation: ...]`
//!    - `[系统唤醒 · 子任务进展回报]` / `[系统唤醒 · 事项拍板回执]` / `[系统唤醒 · 事项评论]`
//!    - Unprefixed Keel internal wake instruction lines (`以下受委派的子任务线程有新进展…`,
//!      `如需继续等待其余子任务，简要记录进展并直接结束本轮即可（无需轮询）。`, etc.).
//!
//! **Preservation & Performance guarantees**:
//! - Strictly O(N) time and O(1) bounded memory (iterative loop, zero recursion, bounded lookahead).
//! - Zero line buffering on normal prose (including lines like `username = ...` or `<USER_REQUEST> 标签...`).
//! - Content inside CommonMark fenced code blocks (```` ``` ```` / `~~~`) is NEVER modified.
//! - Content inside inline backtick code spans (e.g. `` `</USER_REQUEST>` ``) is NEVER modified,
//!   and backticked tags inside a leaked `<USER_REQUEST>` summary never escape suppression early.
//! - Normal prose referencing XML tags inline or at line start without an envelope payload is NEVER truncated.

const OPEN_USER_REQUEST: &str = "<USER_REQUEST>";
const CLOSE_USER_REQUEST: &str = "</USER_REQUEST>";
const OPEN_ADDITIONAL_METADATA: &str = "<ADDITIONAL_METADATA>";
const CLOSE_ADDITIONAL_METADATA: &str = "</ADDITIONAL_METADATA>";
const OPEN_USER_SETTINGS_CHANGE: &str = "<USER_SETTINGS_CHANGE>";
const CLOSE_USER_SETTINGS_CHANGE: &str = "</USER_SETTINGS_CHANGE>";

const BOT_ENVELOPE_PREFIX: &str = "[Keel Bot Standalone Conversation:";
const WAKE_HEADER_PREFIX: &str = "[系统唤醒 · ";
const USER_REQUEST_SECTION_HEADER: &str = "[User Request]";

const WAKE_INTRO_LINE: &str = "以下受委派的子任务线程有新进展，请审阅并决定下一步行动：";
const WAKE_FOOTER_WAIT: &str =
    "如需继续等待其余子任务，简要记录进展并直接结束本轮即可（无需轮询）。";
const WAKE_FOOTER_QUESTION_WAIT: &str =
    "处理完上述提问后可直接结束本轮，其余运行中的子任务完成后会自动再次唤醒你。";
const WAKE_FOOTER_ALL_DONE: &str =
    "所有子任务均已收敛完成。请直接向用户汇总整体交付结果、改动要点与验证结论。";
const WAKE_FOOTER_DECISION_PREFIX: &str =
    "请根据主人的拍板结论继续推进任务，或调用 `bot_todo(update)`";
const WAKE_FOOTER_COMMENT_PREFIX: &str =
    "请结合当前上下文处理此评论；如需更新事项状态或补充记录请调用 `bot_todo(update)`";
const WAKE_FOOTER_REPLY_CHILD_PREFIX: &str = "→ 请调用 `reply_child(";
const WAKE_REMAINING_PREFIX: &str = "当前仍有 ";
const WAKE_REMAINING_NEEDLE: &str = "个子任务未完结：";

const MAX_LOOKAHEAD_LINE_BYTES: usize = 256;
const MAX_INLINE_PAYLOAD_HOLD_BYTES: usize = 256;
const MAX_TRAILING_WS_HOLD_BYTES: usize = 64;
const MAX_SUPPRESSED_LINE_BYTES: usize = 8192;

const XML_TAGS: [&str; 6] = [
    OPEN_USER_REQUEST,
    CLOSE_USER_REQUEST,
    OPEN_ADDITIONAL_METADATA,
    CLOSE_ADDITIONAL_METADATA,
    OPEN_USER_SETTINGS_CHANGE,
    CLOSE_USER_SETTINGS_CHANGE,
];

/// Exact-line markers (may only have trailing horizontal whitespace, never arbitrary suffix chars).
const EXACT_LINE_MARKERS: [&str; 9] = [
    "user",
    USER_REQUEST_SECTION_HEADER,
    CLOSE_USER_REQUEST,
    CLOSE_ADDITIONAL_METADATA,
    CLOSE_USER_SETTINGS_CHANGE,
    WAKE_INTRO_LINE,
    WAKE_FOOTER_WAIT,
    WAKE_FOOTER_QUESTION_WAIT,
    WAKE_FOOTER_ALL_DONE,
];

/// Prefix-line markers (legitimate envelope headers that continue on the same line).
const PREFIX_LINE_MARKERS: [&str; 7] = [
    "```",
    "~~~",
    BOT_ENVELOPE_PREFIX,
    WAKE_HEADER_PREFIX,
    WAKE_FOOTER_DECISION_PREFIX,
    WAKE_FOOTER_COMMENT_PREFIX,
    WAKE_REMAINING_PREFIX,
];

/// Known internal payload prefixes that may appear immediately after `<USER_REQUEST>`,
/// `<ADDITIONAL_METADATA>`, or `<USER_SETTINGS_CHANGE>` on the same line.
const KNOWN_USER_REQUEST_PAYLOADS: [&str; 4] = [
    BOT_ENVELOPE_PREFIX,
    WAKE_HEADER_PREFIX,
    USER_REQUEST_SECTION_HEADER,
    "[Attached Local Paths",
];
const KNOWN_METADATA_PAYLOADS: [&str; 2] = [
    "The current local time is:",
    "The user has uploaded ",
];
const KNOWN_SETTINGS_PAYLOADS: [&str; 1] = ["The user changed setting "];

#[derive(Debug, Clone, PartialEq, Eq)]
enum PendingKind {
    /// Bare `user` role line before a possible `<USER_REQUEST>` / bot envelope / wake block.
    BareUserRole,
    /// Bare `[User Request]` (or `user\n[User Request]`) line before a possible `[系统唤醒 · ...]` block.
    UserRequestHeader,
    /// `当前仍有 N 个子任务未完结：...` line before a possible Keel wake footer instruction line.
    RemainingChildrenLine,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum SanitizerMode {
    Normal {
        open_fence: Option<(u8, usize)>,
    },
    PendingLine {
        kind: PendingKind,
        held: String,
    },
    SuppressUntilTag {
        close_tag: &'static str,
        inner_fence: Option<(u8, usize)>,
    },
    SuppressBotEnvelope {
        inner_fence: Option<(u8, usize)>,
    },
    SuppressWakePayload {
        inner_fence: Option<(u8, usize)>,
    },
    /// Seen `→ 请调用 \`reply_child(...)` inside a raw wake block; check the next non-empty line
    /// to see if more wake items/footers follow or if real assistant output has resumed.
    SuppressWakeMaybeDone,
}

/// Incremental streaming sanitizer stored inside `TurnCollector` and remote Bot stream forwarders.
#[derive(Debug, Clone)]
pub struct StreamingAssistantSanitizer {
    mode: SanitizerMode,
    /// Holds bytes of the current incomplete line only while we have NOT yet committed to
    /// pass-through on this line (or while inside a suppressed state / fence line check).
    line_buf: String,
    /// True once the current incomplete line is already known not to start with any line-level
    /// special marker, allowing immediate byte-by-byte streaming.
    line_pass_through: bool,
    /// Holds a tiny mid-line `<...` suffix while checking whether an unquoted `<TAG>\n` / `</TAG>`
    /// envelope boundary or known-payload single-line `<TAG>...</TAG>` is split across chunks.
    inline_tag_hold: String,
    /// Active inline code backtick run length on the current pass-through line (0 = outside code).
    inline_code_ticks: usize,
    /// Pending consecutive backticks currently being counted (already emitted to `out`!).
    pending_ticks: usize,
    /// True if the previous character outside inline code was an unescaped `\`.
    prev_backslash: bool,
    /// Tracks whether the previous chunk ended with `\r` so split `\r` + `\n` emits a single `\n`.
    last_was_cr: bool,
    /// Tracks whether any leaked block/tag was actually stripped during this turn.
    stripped_any: bool,
    /// Tracks whether any non-whitespace output has been emitted yet in this turn.
    emitted_any: bool,
    /// Holds trailing newline(s) right after normal text when we haven't seen whether the next
    /// line starts a suppressed synthetic block (bounded to prevent blank-line bloat).
    deferred_nl: String,
}

impl Default for StreamingAssistantSanitizer {
    fn default() -> Self {
        Self::new()
    }
}

impl StreamingAssistantSanitizer {
    pub fn new() -> Self {
        Self {
            mode: SanitizerMode::Normal { open_fence: None },
            line_buf: String::new(),
            line_pass_through: false,
            inline_tag_hold: String::new(),
            inline_code_ticks: 0,
            pending_ticks: 0,
            prev_backslash: false,
            last_was_cr: false,
            stripped_any: false,
            emitted_any: false,
            deferred_nl: String::new(),
        }
    }

    pub fn stripped_any(&self) -> bool {
        self.stripped_any
    }

    /// Feed the next raw streaming delta chunk and return the immediately safe-to-emit slice.
    pub fn push(&mut self, chunk: &str) -> String {
        if chunk.is_empty() {
            return String::new();
        }
        let mut out = String::new();
        let mut slice = chunk;
        if self.last_was_cr {
            self.last_was_cr = false;
            if let Some(after_lf) = slice.strip_prefix('\n') {
                slice = after_lf;
                if slice.is_empty() {
                    return out;
                }
            }
        }
        if slice.ends_with('\r') {
            self.last_was_cr = true;
        }
        let normalized;
        let input = if slice.contains('\r') {
            normalized = slice.replace("\r\n", "\n").replace('\r', "\n");
            normalized.as_str()
        } else {
            slice
        };

        let mut rest = input;
        while !rest.is_empty() {
            if let Some(nl_idx) = rest.find('\n') {
                let before_nl = &rest[..nl_idx];
                rest = &rest[nl_idx + 1..];

                if self.line_pass_through {
                    self.feed_pass_through_segment(before_nl, &mut out);
                    self.finish_pass_through_line(&mut out);
                } else {
                    self.line_buf.push_str(before_nl);
                    let line = std::mem::take(&mut self.line_buf);
                    self.process_complete_line(&line, true, &mut out);
                }
            } else {
                if self.line_pass_through {
                    self.feed_pass_through_segment(rest, &mut out);
                } else {
                    self.line_buf.push_str(rest);
                    self.try_commit_partial_line(&mut out);
                }
                break;
            }
        }
        out
    }

    /// Flush any benign buffered prefix at end-of-turn while permanently dropping any unclosed
    /// suppressed XML/wake/bot envelope.
    pub fn finish(&mut self) -> String {
        let mut out = String::new();
        self.last_was_cr = false;

        if self.line_pass_through {
            // Note: backticks counted in `pending_ticks` were ALREADY emitted to `out` in
            // `feed_pass_through_segment`, so only reset counters here (never re-emit!).
            self.pending_ticks = 0;
            self.prev_backslash = false;
            if !self.inline_tag_hold.is_empty() {
                let held = std::mem::take(&mut self.inline_tag_hold);
                let trimmed_held = held.trim();
                if is_orphan_xml_tag(trimmed_held)
                    || is_known_inline_envelope_hold(trimmed_held).is_some()
                {
                    self.stripped_any = true;
                } else {
                    if !trimmed_held.is_empty() {
                        self.emitted_any = true;
                    }
                    out.push_str(&held);
                }
            }
            self.line_pass_through = false;
            self.inline_code_ticks = 0;
        } else if !self.line_buf.is_empty() {
            let tail = std::mem::take(&mut self.line_buf);
            self.process_complete_line(&tail, false, &mut out);
        }

        // Flush a benign held role/header line if the turn genuinely ended right after it.
        if let SanitizerMode::PendingLine { held, .. } =
            std::mem::replace(&mut self.mode, SanitizerMode::Normal { open_fence: None })
        {
            self.flush_deferred_nl(&mut out);
            if !held.trim().is_empty() {
                self.emitted_any = true;
            }
            out.push_str(&held);
        }

        if !self.stripped_any && !self.deferred_nl.is_empty() {
            out.push_str(&std::mem::take(&mut self.deferred_nl));
        } else {
            self.deferred_nl.clear();
        }

        out
    }

    fn flush_deferred_nl(&mut self, out: &mut String) {
        if !self.deferred_nl.is_empty() {
            out.push_str(&std::mem::take(&mut self.deferred_nl));
        }
    }

    fn push_deferred_nl(&mut self, nl_chunk: &str) {
        let current_nls = self.deferred_nl.bytes().filter(|&b| b == b'\n').count();
        if current_nls >= 2 && self.stripped_any {
            return;
        }
        if self.deferred_nl.len() + nl_chunk.len() > MAX_TRAILING_WS_HOLD_BYTES {
            // Keep clean blank-line separation without unbounded memory growth.
            let nl_count = (current_nls + nl_chunk.bytes().filter(|&b| b == b'\n').count()).min(2);
            self.deferred_nl.clear();
            for _ in 0..nl_count {
                self.deferred_nl.push('\n');
            }
            return;
        }
        self.deferred_nl.push_str(nl_chunk);
    }

    fn try_commit_partial_line(&mut self, out: &mut String) {
        match &self.mode {
            SanitizerMode::SuppressUntilTag { .. }
            | SanitizerMode::SuppressBotEnvelope { .. }
            | SanitizerMode::SuppressWakePayload { .. } => {
                if self.line_buf.len() > MAX_SUPPRESSED_LINE_BYTES {
                    let keep_from = floor_char_boundary(&self.line_buf, self.line_buf.len() - 128);
                    self.line_buf.drain(..keep_from);
                }
                return;
            }
            SanitizerMode::SuppressWakeMaybeDone => {
                let trimmed = self.line_buf.trim_start_matches([' ', '\t']);
                if trimmed.is_empty() {
                    if self.line_buf.len() > MAX_LOOKAHEAD_LINE_BYTES {
                        self.line_buf.clear();
                    }
                    return;
                }
                // Never mutate `self.mode` on a partial line: only keep unambiguous long
                // continuation prefixes buffered in O(1) memory and let `process_complete_line`
                // decide once `\n`/EOF arrives (prevents `</USER_REQUEST> 标签...` split at `>`
                // from prematurely locking into `SuppressWakePayload`).
                if is_confirmed_wake_continuation_prefix(trimmed) {
                    cap_confirmed_line_buf(&mut self.line_buf);
                    return;
                }
                if self.line_buf.len() <= MAX_LOOKAHEAD_LINE_BYTES
                    && could_continue_wake_after_reply_child(trimmed)
                {
                    return;
                }
                // Definitely real assistant text resuming after single-child question wake!
                self.mode = SanitizerMode::Normal { open_fence: None };
                // Fall through to normal partial-line check below.
            }
            SanitizerMode::Normal {
                open_fence: Some((fence_char, fence_len)),
            } => {
                if self.line_buf.len() > MAX_LOOKAHEAD_LINE_BYTES
                    || !could_be_closing_fence_prefix(&self.line_buf, *fence_char, *fence_len)
                {
                    self.flush_deferred_nl(out);
                    let partial = std::mem::take(&mut self.line_buf);
                    if !partial.trim().is_empty() {
                        self.emitted_any = true;
                    }
                    out.push_str(&partial);
                    self.line_pass_through = true;
                }
                return;
            }
            SanitizerMode::PendingLine { .. } => {
                let trimmed = self.line_buf.trim_start_matches([' ', '\t']);
                if trimmed.is_empty() {
                    if self.line_buf.len() <= MAX_LOOKAHEAD_LINE_BYTES {
                        return;
                    }
                }
                let confirmed_trigger = match &self.mode {
                    SanitizerMode::PendingLine {
                        kind: PendingKind::BareUserRole,
                        ..
                    } => {
                        is_opening_xml_envelope_line(trimmed, OPEN_USER_REQUEST)
                            || trimmed.starts_with(BOT_ENVELOPE_PREFIX)
                            || is_confirmed_wake_header_prefix(trimmed)
                    }
                    SanitizerMode::PendingLine {
                        kind: PendingKind::UserRequestHeader,
                        ..
                    } => is_confirmed_wake_header_prefix(trimmed),
                    _ => false,
                };
                if confirmed_trigger {
                    cap_confirmed_line_buf(&mut self.line_buf);
                    return;
                }
                let can_trigger = if self.line_buf.len() > MAX_LOOKAHEAD_LINE_BYTES {
                    false
                } else {
                    match &self.mode {
                        SanitizerMode::PendingLine {
                            kind: PendingKind::BareUserRole,
                            ..
                        } => could_trigger_after_bare_user(trimmed),
                        SanitizerMode::PendingLine {
                            kind: PendingKind::UserRequestHeader,
                            ..
                        } => could_trigger_after_user_request_header(trimmed),
                        SanitizerMode::PendingLine {
                            kind: PendingKind::RemainingChildrenLine,
                            ..
                        } => could_trigger_after_remaining_children(trimmed),
                        _ => false,
                    }
                };
                if !can_trigger {
                    if let SanitizerMode::PendingLine { held, .. } = std::mem::replace(
                        &mut self.mode,
                        SanitizerMode::Normal { open_fence: None },
                    ) {
                        self.flush_deferred_nl(out);
                        if !held.trim().is_empty() {
                            self.emitted_any = true;
                        }
                        out.push_str(&held);
                    }
                    // Fall through to normal partial-line check for `self.line_buf`.
                } else {
                    return;
                }
            }
            SanitizerMode::Normal { open_fence: None } => {}
        }

        // Now definitely in `Normal { open_fence: None }`.
        let trimmed = self.line_buf.trim_start_matches([' ', '\t']);
        if trimmed.is_empty() {
            if self.line_buf.len() > 16 {
                self.flush_deferred_nl(out);
                let partial = std::mem::take(&mut self.line_buf);
                self.line_pass_through = true;
                self.inline_code_ticks = 0;
                self.pending_ticks = 0;
                self.prev_backslash = false;
                self.feed_pass_through_segment(&partial, out);
            }
            return;
        }

        // Once a line has ALREADY matched a confirmed internal envelope / wake prefix (e.g.
        // a 300-byte Chinese wake footer or `<USER_REQUEST>[Attached Local Paths: ...]`), keep it
        // buffered with O(1) bounded memory instead of prematurely flushing it as prose at 256B.
        if is_confirmed_sensitive_line_prefix(trimmed) {
            cap_confirmed_line_buf(&mut self.line_buf);
            return;
        }

        if self.line_buf.len() <= MAX_LOOKAHEAD_LINE_BYTES
            && could_start_sensitive_or_fence_line(trimmed)
        {
            return;
        }

        // Fast path: guaranteed normal line -> stream immediately!
        self.flush_deferred_nl(out);
        let partial = std::mem::take(&mut self.line_buf);
        self.line_pass_through = true;
        self.inline_code_ticks = 0;
        self.pending_ticks = 0;
        self.prev_backslash = false;
        self.feed_pass_through_segment(&partial, out);
    }

    fn feed_pass_through_segment(&mut self, seg: &str, out: &mut String) {
        if seg.is_empty() {
            return;
        }
        if matches!(
            self.mode,
            SanitizerMode::Normal {
                open_fence: Some(_)
            }
        ) {
            if !seg.trim().is_empty() {
                self.emitted_any = true;
            }
            out.push_str(seg);
            return;
        }

        // Fast path when outside inline code, no pending hold, and segment has no special chars.
        if self.inline_code_ticks == 0
            && self.pending_ticks == 0
            && !self.prev_backslash
            && self.inline_tag_hold.is_empty()
            && !seg.contains('`')
            && !seg.contains('<')
            && !seg.contains('\\')
        {
            if !seg.trim().is_empty() {
                self.emitted_any = true;
            }
            out.push_str(seg);
            return;
        }

        for ch in seg.chars() {
            if !self.inline_tag_hold.is_empty() {
                let gt_pos = self.inline_tag_hold.find('>');
                self.inline_tag_hold.push(ch);

                if let Some(gt_idx) = gt_pos {
                    let open_part = &self.inline_tag_hold[..=gt_idx];
                    if let Some(close_tag) = opening_xml_tag_to_close(open_part) {
                        let after_open = &self.inline_tag_hold[gt_idx + 1..];
                        // 1. Only trailing horizontal whitespace so far (bounded) -> keep waiting
                        //    for `\n` (end-of-line `<TAG>\n` envelope opener).
                        if after_open.bytes().all(|b| b == b' ' || b == b'\t')
                            && after_open.len() <= MAX_TRAILING_WS_HOLD_BYTES
                        {
                            continue;
                        }
                        // 2. If content after `<TAG>` has ALREADY matched a known internal payload
                        //    prefix, NEVER fall back to prose (even if it contains backticks or
                        //    exceeds 256 bytes); bound memory via prefix+tail window so `ends_with`
                        //    and line-end `is_known_inline_envelope_hold` both stay exact.
                        let payload_trimmed = after_open.trim_start_matches([' ', '\t']);
                        if is_known_payload_for_tag(open_part, payload_trimmed) {
                            if after_open.ends_with(close_tag) {
                                self.inline_tag_hold.clear();
                                self.stripped_any = true;
                            } else if self.inline_tag_hold.len() > MAX_INLINE_PAYLOAD_HOLD_BYTES {
                                cap_confirmed_inline_hold(&mut self.inline_tag_hold);
                            }
                            continue;
                        }
                        // 3. Still probing an unconfirmed prefix of a known payload: bounded & no backticks.
                        if ch != '`'
                            && self.inline_tag_hold.len() <= MAX_INLINE_PAYLOAD_HOLD_BYTES
                            && could_be_known_payload_for_tag(open_part, payload_trimmed)
                        {
                            continue;
                        }
                        // Definitely prose mentioning `<TAG>` -> flush verbatim immediately!
                        let flushed = std::mem::take(&mut self.inline_tag_hold);
                        self.flush_inline_hold_as_prose(&flushed, ch, out);
                        continue;
                    }

                    // Previously saw a closing tag (`</USER_REQUEST>` etc.): allow ONLY bounded
                    // trailing spaces/tabs (O(1) per-char check) to see if it sits at end-of-line.
                    let after_len = self.inline_tag_hold.len() - (gt_idx + 1);
                    if (ch == ' ' || ch == '\t') && after_len <= MAX_TRAILING_WS_HOLD_BYTES {
                        continue;
                    }
                    // Followed by prose text -> emit verbatim!
                    let flushed = std::mem::take(&mut self.inline_tag_hold);
                    self.flush_inline_hold_as_prose(&flushed, ch, out);
                    continue;
                }

                if ch == '>' {
                    let tag = std::mem::take(&mut self.inline_tag_hold);
                    if opening_xml_tag_to_close(tag.as_str()).is_some()
                        || is_closing_xml_tag(tag.as_str())
                    {
                        self.inline_tag_hold = tag;
                    } else {
                        self.emitted_any = true;
                        out.push_str(&tag);
                    }
                    continue;
                }

                if !is_xml_tag_prefix(&self.inline_tag_hold) {
                    let flushed = std::mem::take(&mut self.inline_tag_hold);
                    self.flush_inline_hold_as_prose(&flushed, ch, out);
                }
                continue;
            }

            if self.prev_backslash {
                self.prev_backslash = false;
                if !ch.is_whitespace() {
                    self.emitted_any = true;
                }
                out.push(ch);
                continue;
            }

            if ch == '`' {
                self.pending_ticks += 1;
                self.emitted_any = true;
                out.push('`');
                continue;
            }

            if self.pending_ticks > 0 {
                let run = self.pending_ticks;
                self.pending_ticks = 0;
                if self.inline_code_ticks == 0 {
                    self.inline_code_ticks = run;
                } else if self.inline_code_ticks == run {
                    self.inline_code_ticks = 0;
                }
            }

            if ch == '\\' && self.inline_code_ticks == 0 {
                self.prev_backslash = true;
                self.emitted_any = true;
                out.push('\\');
                continue;
            }

            if ch == '<' && self.inline_code_ticks == 0 {
                self.inline_tag_hold.push('<');
                continue;
            }

            if !ch.is_whitespace() {
                self.emitted_any = true;
            }
            out.push(ch);
        }
    }

    fn flush_inline_hold_as_prose(&mut self, flushed: &str, last_ch: char, out: &mut String) {
        self.emitted_any = true;
        if last_ch == '<' {
            out.push_str(&flushed[..flushed.len() - 1]);
            self.inline_tag_hold.push('<');
        } else {
            out.push_str(flushed);
            if last_ch == '`' {
                self.pending_ticks = 1;
            } else if last_ch == '\\' {
                self.prev_backslash = true;
            }
        }
    }

    fn finish_pass_through_line(&mut self, out: &mut String) {
        self.pending_ticks = 0;
        self.inline_code_ticks = 0;
        self.prev_backslash = false;
        self.line_pass_through = false;

        if !self.inline_tag_hold.is_empty() {
            let held = std::mem::take(&mut self.inline_tag_hold);
            let trimmed_held = held.trim();
            if let Some(close_tag) = is_known_inline_envelope_hold(trimmed_held) {
                self.stripped_any = true;
                self.mode = SanitizerMode::SuppressUntilTag {
                    close_tag,
                    inner_fence: None,
                };
                self.push_deferred_nl("\n");
                return;
            }
            if is_closing_xml_tag(trimmed_held) {
                self.stripped_any = true;
                self.push_deferred_nl("\n");
                return;
            }
            if !trimmed_held.is_empty() {
                self.emitted_any = true;
            }
            out.push_str(&held);
        }

        if matches!(
            self.mode,
            SanitizerMode::Normal {
                open_fence: Some(_)
            }
        ) {
            out.push('\n');
        } else {
            self.push_deferred_nl("\n");
        }
    }

    /// Iterative (non-recursive) complete-line processor immune to stack-overflow DoS.
    fn process_complete_line(&mut self, initial_line: &str, has_nl: bool, out: &mut String) {
        let mut cur_line: &str = initial_line;

        loop {
            let trimmed = cur_line.trim();

            match &mut self.mode {
                SanitizerMode::SuppressUntilTag {
                    close_tag,
                    inner_fence,
                } => {
                    let close_tag = *close_tag;
                    if let Some((f_ch, f_len)) = *inner_fence {
                        if is_closing_fence_line(cur_line, f_ch, f_len) {
                            *inner_fence = None;
                        }
                        return;
                    }
                    if let Some((f_ch, f_len)) = parse_opening_fence_line(cur_line) {
                        *inner_fence = Some((f_ch, f_len));
                        return;
                    }
                    if trimmed == close_tag {
                        self.mode = SanitizerMode::Normal { open_fence: None };
                        return;
                    }
                    if let Some(after_close) = find_unquoted_close_tag_tail(cur_line, close_tag) {
                        self.mode = SanitizerMode::Normal { open_fence: None };
                        let after_trimmed = after_close.trim();
                        if !after_trimmed.is_empty() {
                            cur_line = after_close;
                            continue;
                        }
                    }
                    return;
                }
                SanitizerMode::SuppressBotEnvelope { inner_fence } => {
                    if let Some((f_ch, f_len)) = *inner_fence {
                        if is_closing_fence_line(cur_line, f_ch, f_len) {
                            *inner_fence = None;
                        }
                        return;
                    }
                    if let Some((f_ch, f_len)) = parse_opening_fence_line(cur_line) {
                        *inner_fence = Some((f_ch, f_len));
                        return;
                    }
                    if trimmed == CLOSE_USER_REQUEST {
                        self.mode = SanitizerMode::Normal { open_fence: None };
                    } else if let Some(after_close) =
                        find_unquoted_close_tag_tail(cur_line, CLOSE_USER_REQUEST)
                    {
                        self.mode = SanitizerMode::Normal { open_fence: None };
                        if !after_close.trim().is_empty() {
                            cur_line = after_close;
                            continue;
                        }
                    } else if is_definitive_wake_footer_line(trimmed) {
                        self.mode = SanitizerMode::Normal { open_fence: None };
                    } else if trimmed.starts_with(WAKE_FOOTER_REPLY_CHILD_PREFIX) {
                        self.mode = SanitizerMode::SuppressWakeMaybeDone;
                    }
                    return;
                }
                SanitizerMode::SuppressWakePayload { inner_fence } => {
                    if let Some((f_ch, f_len)) = *inner_fence {
                        if is_closing_fence_line(cur_line, f_ch, f_len) {
                            *inner_fence = None;
                        }
                        return;
                    }
                    if let Some((f_ch, f_len)) = parse_opening_fence_line(cur_line) {
                        *inner_fence = Some((f_ch, f_len));
                        return;
                    }
                    if trimmed == CLOSE_USER_REQUEST {
                        self.mode = SanitizerMode::Normal { open_fence: None };
                    } else if let Some(after_close) =
                        find_unquoted_close_tag_tail(cur_line, CLOSE_USER_REQUEST)
                    {
                        self.mode = SanitizerMode::Normal { open_fence: None };
                        if !after_close.trim().is_empty() {
                            cur_line = after_close;
                            continue;
                        }
                    } else if is_definitive_wake_footer_line(trimmed) {
                        self.mode = SanitizerMode::Normal { open_fence: None };
                    } else if trimmed.starts_with(WAKE_FOOTER_REPLY_CHILD_PREFIX) {
                        self.mode = SanitizerMode::SuppressWakeMaybeDone;
                    }
                    return;
                }
                SanitizerMode::SuppressWakeMaybeDone => {
                    if trimmed.is_empty() {
                        return;
                    }
                    if is_wake_continuation_after_reply_child(trimmed) {
                        self.mode = SanitizerMode::SuppressWakePayload { inner_fence: None };
                        // Re-evaluate this line under `SuppressWakePayload` (in case it is itself a footer).
                        continue;
                    }
                    self.mode = SanitizerMode::Normal { open_fence: None };
                    continue;
                }
                SanitizerMode::PendingLine { .. } => {
                    let SanitizerMode::PendingLine { kind, held } = std::mem::replace(
                        &mut self.mode,
                        SanitizerMode::Normal { open_fence: None },
                    ) else {
                        unreachable!()
                    };
                    let triggers = match kind {
                        PendingKind::BareUserRole => {
                            is_opening_xml_envelope_line(trimmed, OPEN_USER_REQUEST)
                                || trimmed.starts_with(BOT_ENVELOPE_PREFIX)
                                || is_wake_header_line(trimmed)
                                || trimmed == USER_REQUEST_SECTION_HEADER
                        }
                        PendingKind::UserRequestHeader => {
                            is_wake_header_line(trimmed) || trimmed == WAKE_INTRO_LINE
                        }
                        PendingKind::RemainingChildrenLine => {
                            trimmed == WAKE_FOOTER_WAIT || trimmed == WAKE_FOOTER_QUESTION_WAIT
                        }
                    };

                    if triggers {
                        if kind == PendingKind::BareUserRole && trimmed == USER_REQUEST_SECTION_HEADER
                        {
                            // Wait 1 more line without setting `stripped_any` yet: if line 3 is
                            // normal prose, we emit both held lines untouched!
                            let mut combined = held;
                            combined.push_str(cur_line);
                            if has_nl {
                                combined.push('\n');
                            }
                            self.mode = SanitizerMode::PendingLine {
                                kind: PendingKind::UserRequestHeader,
                                held: combined,
                            };
                            return;
                        }
                        self.stripped_any = true;
                        if kind == PendingKind::RemainingChildrenLine {
                            return;
                        }
                        continue;
                    } else {
                        self.flush_deferred_nl(out);
                        if !held.trim().is_empty() {
                            self.emitted_any = true;
                        }
                        out.push_str(&held);
                        continue;
                    }
                }
                SanitizerMode::Normal {
                    open_fence: Some((fence_char, fence_len)),
                } => {
                    let (f_ch, f_len) = (*fence_char, *fence_len);
                    self.flush_deferred_nl(out);
                    if !cur_line.trim().is_empty() {
                        self.emitted_any = true;
                    }
                    out.push_str(cur_line);
                    if has_nl {
                        out.push('\n');
                    }
                    if is_closing_fence_line(cur_line, f_ch, f_len) {
                        self.mode = SanitizerMode::Normal { open_fence: None };
                    }
                    return;
                }
                SanitizerMode::Normal { open_fence: None } => {}
            }

            // --- Now in `Normal { open_fence: None }` ---

            // 0. Blank line: defer newlines cleanly.
            if trimmed.is_empty() && has_nl {
                if self.emitted_any || !self.stripped_any {
                    let mut nl = String::with_capacity(cur_line.len() + 1);
                    nl.push_str(cur_line);
                    nl.push('\n');
                    self.push_deferred_nl(&nl);
                }
                return;
            }

            // 1. CommonMark code fence opener (```` ``` ```` or `~~~`)
            if let Some((fence_char, fence_len)) = parse_opening_fence_line(cur_line) {
                self.flush_deferred_nl(out);
                out.push_str(cur_line);
                if has_nl {
                    out.push('\n');
                }
                self.emitted_any = true;
                self.mode = SanitizerMode::Normal {
                    open_fence: Some((fence_char, fence_len)),
                };
                return;
            }

            // 2. Standalone XML envelope opening tags
            if let Some(close_tag) = opening_xml_tag_to_close(trimmed) {
                self.stripped_any = true;
                self.mode = SanitizerMode::SuppressUntilTag {
                    close_tag,
                    inner_fence: None,
                };
                return;
            }

            // 2b. Line starting with `<TAG><known internal payload>...` (never triggers on prose
            //     like `<USER_REQUEST> 标签会在 AGY 异常续写时泄漏...`!)
            if let Some((open_tag, close_tag)) = opening_xml_tag_prefix_pair(trimmed) {
                if let Some(after_open) = trimmed.strip_prefix(open_tag) {
                    let payload_trimmed = after_open.trim_start_matches([' ', '\t']);
                    if is_known_payload_for_tag(open_tag, payload_trimmed) {
                        self.stripped_any = true;
                        if let Some(after_close) =
                            find_unquoted_close_tag_tail(after_open, close_tag)
                        {
                            let rem = after_close.trim();
                            if !rem.is_empty() {
                                cur_line = after_close;
                                continue;
                            }
                            return;
                        }
                        self.mode = SanitizerMode::SuppressUntilTag {
                            close_tag,
                            inner_fence: None,
                        };
                        return;
                    }
                }
            }

            // 3. Orphan standalone closing XML tags
            if is_closing_xml_tag(trimmed) {
                self.stripped_any = true;
                return;
            }

            // 4. Raw Keel Bot persona envelope header without `<USER_REQUEST>`
            if trimmed.starts_with(BOT_ENVELOPE_PREFIX) {
                self.stripped_any = true;
                self.mode = SanitizerMode::SuppressBotEnvelope { inner_fence: None };
                return;
            }

            // 5. Raw Keel system wake header or wake intro line without `<USER_REQUEST>`
            if is_wake_header_line(trimmed) || trimmed == WAKE_INTRO_LINE {
                self.stripped_any = true;
                self.mode = SanitizerMode::SuppressWakePayload { inner_fence: None };
                return;
            }

            // 6. Orphan standalone Keel wake footer system-instruction line (also handle glued
            //    `</USER_REQUEST><ADDITIONAL_METADATA>` tail on the same line!)
            if is_definitive_wake_footer_line(trimmed) {
                self.stripped_any = true;
                if let Some(after_close) =
                    find_unquoted_close_tag_tail(cur_line, CLOSE_USER_REQUEST)
                {
                    if !after_close.trim().is_empty() {
                        cur_line = after_close;
                        continue;
                    }
                }
                return;
            }

            // 7. Single-line lookahead candidates (only when line ends with `\n`)
            if has_nl {
                if trimmed == "user" {
                    let mut held = String::with_capacity(cur_line.len() + 1);
                    held.push_str(cur_line);
                    held.push('\n');
                    self.mode = SanitizerMode::PendingLine {
                        kind: PendingKind::BareUserRole,
                        held,
                    };
                    return;
                }
                if trimmed == USER_REQUEST_SECTION_HEADER {
                    let mut held = String::with_capacity(cur_line.len() + 1);
                    held.push_str(cur_line);
                    held.push('\n');
                    self.mode = SanitizerMode::PendingLine {
                        kind: PendingKind::UserRequestHeader,
                        held,
                    };
                    return;
                }
                if is_remaining_children_line(trimmed) {
                    let mut held = String::with_capacity(cur_line.len() + 1);
                    held.push_str(cur_line);
                    held.push('\n');
                    self.mode = SanitizerMode::PendingLine {
                        kind: PendingKind::RemainingChildrenLine,
                        held,
                    };
                    return;
                }
            }

            // 8. Normal line: pass through inline-code-aware XML edge check
            self.flush_deferred_nl(out);
            self.line_pass_through = true;
            self.inline_code_ticks = 0;
            self.pending_ticks = 0;
            self.prev_backslash = false;
            self.feed_pass_through_segment(cur_line, out);
            if has_nl {
                self.finish_pass_through_line(out);
            } else {
                self.pending_ticks = 0;
                self.inline_code_ticks = 0;
                self.prev_backslash = false;
                self.line_pass_through = false;
                if !self.inline_tag_hold.is_empty() {
                    let held = std::mem::take(&mut self.inline_tag_hold);
                    let trimmed_held = held.trim();
                    if is_orphan_xml_tag(trimmed_held)
                        || is_known_inline_envelope_hold(trimmed_held).is_some()
                    {
                        self.stripped_any = true;
                    } else {
                        if !trimmed_held.is_empty() {
                            self.emitted_any = true;
                        }
                        out.push_str(&held);
                    }
                }
            }
            return;
        }
    }
}

/// Strip leading and trailing empty/whitespace-only lines while preserving interior lines and
/// trailing spaces on content lines (safe for code blocks).
pub fn trim_edge_blank_lines(s: &str) -> String {
    let lines: Vec<&str> = s.split('\n').collect();
    let mut start = 0;
    while start < lines.len() && lines[start].trim().is_empty() {
        start += 1;
    }
    let mut end = lines.len();
    while end > start && lines[end - 1].trim().is_empty() {
        end -= 1;
    }
    lines[start..end].join("\n")
}

pub const LEGACY_EMPTY_TURN_PLACEHOLDER_FULL: &str = "（本轮未返回文本内容）";
pub const LEGACY_EMPTY_TURN_PLACEHOLDER_ASCII: &str = "(本轮未返回文本内容)";

/// Returns `true` iff the entire trimmed assistant text is the deprecated empty-turn fallback
/// placeholder literal (`（本轮未返回文本内容）` / `(本轮未返回文本内容)`). Normal prose merely
/// mentioning or quoting the phrase is strictly preserved.
#[inline]
pub fn is_legacy_empty_turn_placeholder(raw: &str) -> bool {
    let trimmed = raw.trim();
    trimmed == LEGACY_EMPTY_TURN_PLACEHOLDER_FULL
        || trimmed == LEGACY_EMPTY_TURN_PLACEHOLDER_ASCII
}

/// Deterministic, idempotent full-text sanitizer for finalized assistant output (DB persistence,
/// fallback RPC responses, remote bot turns, and historical display cleaning).
pub fn sanitize_assistant_text(raw: &str) -> String {
    if raw.is_empty() || is_legacy_empty_turn_placeholder(raw) {
        return String::new();
    }
    if !might_contain_leaked_markers(raw) {
        return raw.to_string();
    }
    let mut sanitizer = StreamingAssistantSanitizer::new();
    let mut out = sanitizer.push(raw);
    out.push_str(&sanitizer.finish());
    let cleaned = if sanitizer.stripped_any() {
        trim_edge_blank_lines(&out)
    } else {
        out
    };
    if is_legacy_empty_turn_placeholder(&cleaned) {
        String::new()
    } else {
        cleaned
    }
}

/// Ultra-fast O(N) pre-check so 99.9% of clean finalized messages avoid allocating a state machine.
#[inline]
fn might_contain_leaked_markers(s: &str) -> bool {
    s.contains(OPEN_USER_REQUEST)
        || s.contains(CLOSE_USER_REQUEST)
        || s.contains(OPEN_ADDITIONAL_METADATA)
        || s.contains(CLOSE_ADDITIONAL_METADATA)
        || s.contains(OPEN_USER_SETTINGS_CHANGE)
        || s.contains(CLOSE_USER_SETTINGS_CHANGE)
        || s.contains(WAKE_HEADER_PREFIX)
        || s.contains(BOT_ENVELOPE_PREFIX)
        || s.contains(WAKE_INTRO_LINE)
        || s.contains(WAKE_FOOTER_WAIT)
        || s.contains(WAKE_FOOTER_QUESTION_WAIT)
        || s.contains(WAKE_FOOTER_ALL_DONE)
        || s.contains(WAKE_FOOTER_DECISION_PREFIX)
        || s.contains(WAKE_FOOTER_COMMENT_PREFIX)
}

fn floor_char_boundary(s: &str, mut idx: usize) -> usize {
    if idx >= s.len() {
        return s.len();
    }
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

fn ceil_char_boundary(s: &str, mut idx: usize) -> usize {
    if idx >= s.len() {
        return s.len();
    }
    while idx < s.len() && !s.is_char_boundary(idx) {
        idx += 1;
    }
    idx
}

/// Bound a confirmed sensitive line buffer in O(1) memory while preserving BOTH the confirmed
/// leading prefix (<= 256B after stripping excessive leading whitespace) AND the trailing window
/// (<= 128B) for end-of-line tag detection.
fn cap_confirmed_line_buf(buf: &mut String) {
    if buf.len() > MAX_SUPPRESSED_LINE_BYTES {
        let leading_ws = buf.len() - buf.trim_start_matches([' ', '\t']).len();
        if leading_ws > 16 {
            buf.drain(..leading_ws);
        }
        if buf.len() > MAX_SUPPRESSED_LINE_BYTES {
            let head_end = floor_char_boundary(buf, 256);
            let tail_start = ceil_char_boundary(buf, buf.len().saturating_sub(128));
            if head_end < tail_start {
                buf.drain(head_end..tail_start);
            }
        }
    }
}

/// Bound a confirmed mid-line `<TAG><known payload>` hold in O(1) memory while preserving the
/// `<TAG><known prefix>` (<= 128B) AND the trailing window (<= 64B) for `ends_with(close_tag)`.
fn cap_confirmed_inline_hold(buf: &mut String) {
    if buf.len() > MAX_INLINE_PAYLOAD_HOLD_BYTES {
        let head_end = floor_char_boundary(buf, 128);
        let tail_start = ceil_char_boundary(buf, buf.len().saturating_sub(64));
        if head_end < tail_start {
            buf.drain(head_end..tail_start);
        }
    }
}

fn is_confirmed_wake_header_prefix(trimmed: &str) -> bool {
    trimmed.starts_with(WAKE_HEADER_PREFIX)
        && (!trimmed[WAKE_HEADER_PREFIX.len()..].contains(']')
            || is_wake_header_line(trimmed.trim_end_matches([' ', '\t'])))
}

fn is_confirmed_sensitive_line_prefix(trimmed: &str) -> bool {
    trimmed.starts_with(BOT_ENVELOPE_PREFIX)
        || is_confirmed_wake_header_prefix(trimmed)
        || is_definitive_wake_footer_line(trimmed)
        || is_remaining_children_line(trimmed)
        || is_opening_xml_envelope_line(trimmed, OPEN_USER_REQUEST)
        || is_opening_xml_envelope_line(trimmed, OPEN_ADDITIONAL_METADATA)
        || is_opening_xml_envelope_line(trimmed, OPEN_USER_SETTINGS_CHANGE)
}

/// Unambiguous partial-line prefixes that can stay buffered in `SuppressWakeMaybeDone` without
/// risking false-positive lockout on prose starting with `</USER_REQUEST> 标签...` or quoted exact footers.
fn is_confirmed_wake_continuation_prefix(trimmed: &str) -> bool {
    if trimmed.starts_with("### @")
        || trimmed.starts_with("待回复问题")
        || trimmed.starts_with("候选选项：")
        || trimmed.starts_with("结果摘要：")
        || trimmed.starts_with(WAKE_FOOTER_REPLY_CHILD_PREFIX)
        || is_remaining_children_line(trimmed)
        || trimmed.starts_with(WAKE_FOOTER_DECISION_PREFIX)
        || trimmed.starts_with(WAKE_FOOTER_COMMENT_PREFIX)
    {
        return true;
    }
    if let Some(after) = trimmed.strip_prefix(CLOSE_USER_REQUEST) {
        let rest = after.trim_start_matches([' ', '\t']);
        return !rest.is_empty()
            && (opening_xml_tag_prefix_pair(rest).is_some() || is_closing_xml_tag(rest));
    }
    false
}

fn opening_xml_tag_to_close(trimmed: &str) -> Option<&'static str> {
    match trimmed {
        OPEN_USER_REQUEST => Some(CLOSE_USER_REQUEST),
        OPEN_ADDITIONAL_METADATA => Some(CLOSE_ADDITIONAL_METADATA),
        OPEN_USER_SETTINGS_CHANGE => Some(CLOSE_USER_SETTINGS_CHANGE),
        _ => None,
    }
}

fn opening_xml_tag_prefix_pair(trimmed: &str) -> Option<(&'static str, &'static str)> {
    if trimmed.starts_with(OPEN_USER_REQUEST) {
        Some((OPEN_USER_REQUEST, CLOSE_USER_REQUEST))
    } else if trimmed.starts_with(OPEN_ADDITIONAL_METADATA) {
        Some((OPEN_ADDITIONAL_METADATA, CLOSE_ADDITIONAL_METADATA))
    } else if trimmed.starts_with(OPEN_USER_SETTINGS_CHANGE) {
        Some((OPEN_USER_SETTINGS_CHANGE, CLOSE_USER_SETTINGS_CHANGE))
    } else {
        None
    }
}

fn known_payloads_for_open_tag(open_tag: &str) -> &'static [&'static str] {
    match open_tag {
        OPEN_USER_REQUEST => &KNOWN_USER_REQUEST_PAYLOADS,
        OPEN_ADDITIONAL_METADATA => &KNOWN_METADATA_PAYLOADS,
        OPEN_USER_SETTINGS_CHANGE => &KNOWN_SETTINGS_PAYLOADS,
        _ => &[],
    }
}

fn is_known_payload_for_tag(open_tag: &str, payload_trimmed: &str) -> bool {
    known_payloads_for_open_tag(open_tag)
        .iter()
        .any(|p| payload_trimmed.starts_with(p))
}

fn could_be_known_payload_for_tag(open_tag: &str, payload_trimmed: &str) -> bool {
    if payload_trimmed.is_empty() {
        return true;
    }
    known_payloads_for_open_tag(open_tag)
        .iter()
        .any(|p| p.starts_with(payload_trimmed) || payload_trimmed.starts_with(p))
}

fn is_opening_xml_envelope_line(trimmed: &str, open_tag: &str) -> bool {
    if trimmed == open_tag {
        return true;
    }
    if let Some(after) = trimmed.strip_prefix(open_tag) {
        let payload = after.trim_start_matches([' ', '\t']);
        return is_known_payload_for_tag(open_tag, payload);
    }
    false
}

/// Returns `Some(close_tag)` if `trimmed_held` (buffered in `inline_tag_hold`) is either a bare
/// opening XML envelope tag OR an opening tag glued to a known internal payload prefix.
fn is_known_inline_envelope_hold(trimmed_held: &str) -> Option<&'static str> {
    if let Some(close_tag) = opening_xml_tag_to_close(trimmed_held) {
        return Some(close_tag);
    }
    if let Some((open_tag, close_tag)) = opening_xml_tag_prefix_pair(trimmed_held) {
        if let Some(after) = trimmed_held.strip_prefix(open_tag) {
            let payload = after.trim_start_matches([' ', '\t']);
            if is_known_payload_for_tag(open_tag, payload) {
                return Some(close_tag);
            }
        }
    }
    None
}

fn is_closing_xml_tag(trimmed: &str) -> bool {
    matches!(
        trimmed,
        CLOSE_USER_REQUEST | CLOSE_ADDITIONAL_METADATA | CLOSE_USER_SETTINGS_CHANGE
    )
}

fn is_orphan_xml_tag(trimmed: &str) -> bool {
    is_closing_xml_tag(trimmed) || opening_xml_tag_to_close(trimmed).is_some()
}

fn is_xml_tag_prefix(s: &str) -> bool {
    XML_TAGS.iter().any(|tag| tag.starts_with(s))
}

/// Find `close_tag` outside inline backticks and escapes, ONLY when it sits at end-of-line
/// (followed only by horizontal whitespace) OR immediately before another XML envelope tag
/// (e.g. `</USER_REQUEST><ADDITIONAL_METADATA>`). Returns the trailing slice after `close_tag`.
fn find_unquoted_close_tag_tail<'a>(line: &'a str, close_tag: &str) -> Option<&'a str> {
    if !line.contains(close_tag) {
        return None;
    }
    let bytes = line.as_bytes();
    let mut i = 0;
    let mut inline_ticks: usize = 0;
    while i < bytes.len() {
        if inline_ticks == 0 && bytes[i] == b'\\' {
            i += 1;
            if i < bytes.len() {
                i += line[i..].chars().next().map(|c| c.len_utf8()).unwrap_or(1);
            }
            continue;
        }
        if bytes[i] == b'`' {
            let start = i;
            while i < bytes.len() && bytes[i] == b'`' {
                i += 1;
            }
            let run = i - start;
            if inline_ticks == 0 {
                inline_ticks = run;
            } else if inline_ticks == run {
                inline_ticks = 0;
            }
            continue;
        }
        if inline_ticks == 0 && line[i..].starts_with(close_tag) {
            let after = &line[i + close_tag.len()..];
            let after_trimmed = after.trim_start_matches([' ', '\t']);
            if after_trimmed.is_empty()
                || opening_xml_tag_prefix_pair(after_trimmed).is_some()
                || is_closing_xml_tag(after_trimmed)
            {
                return Some(after);
            }
        }
        // Advance by one UTF-8 character.
        let ch_len = line[i..].chars().next().map(|c| c.len_utf8()).unwrap_or(1);
        i += ch_len;
    }
    None
}

fn is_wake_header_line(trimmed: &str) -> bool {
    trimmed.starts_with(WAKE_HEADER_PREFIX)
        && trimmed.ends_with(']')
        && trimmed.len() > WAKE_HEADER_PREFIX.len() + 1
        && !trimmed[WAKE_HEADER_PREFIX.len()..trimmed.len() - 1].contains(']')
}

fn is_definitive_wake_footer_line(trimmed: &str) -> bool {
    trimmed == WAKE_FOOTER_WAIT
        || trimmed == WAKE_FOOTER_QUESTION_WAIT
        || trimmed == WAKE_FOOTER_ALL_DONE
        || trimmed.starts_with(WAKE_FOOTER_DECISION_PREFIX)
        || trimmed.starts_with(WAKE_FOOTER_COMMENT_PREFIX)
}

fn is_remaining_children_line(trimmed: &str) -> bool {
    trimmed.starts_with(WAKE_REMAINING_PREFIX) && trimmed.contains(WAKE_REMAINING_NEEDLE)
}

fn is_close_user_request_tail_line(trimmed: &str) -> bool {
    if let Some(after) = trimmed.strip_prefix(CLOSE_USER_REQUEST) {
        let rest = after.trim_start_matches([' ', '\t']);
        rest.is_empty()
            || opening_xml_tag_prefix_pair(rest).is_some()
            || is_closing_xml_tag(rest)
    } else {
        false
    }
}

fn is_wake_continuation_after_reply_child(trimmed: &str) -> bool {
    trimmed.starts_with("### @")
        || trimmed.starts_with("待回复问题")
        || trimmed.starts_with("候选选项：")
        || trimmed.starts_with("结果摘要：")
        || trimmed.starts_with(WAKE_FOOTER_REPLY_CHILD_PREFIX)
        || is_remaining_children_line(trimmed)
        || is_definitive_wake_footer_line(trimmed)
        || is_close_user_request_tail_line(trimmed)
}

fn could_continue_wake_after_reply_child(trimmed: &str) -> bool {
    for prefix in [
        "### @",
        "待回复问题",
        "候选选项：",
        "结果摘要：",
        WAKE_FOOTER_REPLY_CHILD_PREFIX,
        WAKE_REMAINING_PREFIX,
        WAKE_FOOTER_WAIT,
        WAKE_FOOTER_QUESTION_WAIT,
        WAKE_FOOTER_ALL_DONE,
        WAKE_FOOTER_DECISION_PREFIX,
        WAKE_FOOTER_COMMENT_PREFIX,
        CLOSE_USER_REQUEST,
    ] {
        if prefix.starts_with(trimmed) || trimmed.starts_with(prefix) {
            return true;
        }
    }
    false
}

/// Returns `true` iff `trimmed` could still become an exact line match (only trailing spaces/tabs allowed).
#[inline]
fn could_match_exact_line(trimmed: &str, exact: &str) -> bool {
    exact.starts_with(trimmed)
        || (trimmed.starts_with(exact)
            && trimmed[exact.len()..]
                .bytes()
                .all(|b| b == b' ' || b == b'\t'))
}

fn could_start_sensitive_or_fence_line(trimmed: &str) -> bool {
    for exact in EXACT_LINE_MARKERS {
        if could_match_exact_line(trimmed, exact) {
            return true;
        }
    }
    for prefix in PREFIX_LINE_MARKERS {
        if prefix.starts_with(trimmed) || trimmed.starts_with(prefix) {
            return true;
        }
    }
    for open_tag in [
        OPEN_USER_REQUEST,
        OPEN_ADDITIONAL_METADATA,
        OPEN_USER_SETTINGS_CHANGE,
    ] {
        if open_tag.starts_with(trimmed) {
            return true;
        }
        if let Some(after) = trimmed.strip_prefix(open_tag) {
            let payload = after.trim_start_matches([' ', '\t']);
            if payload.is_empty() || could_be_known_payload_for_tag(open_tag, payload) {
                return true;
            }
        }
    }
    false
}

fn could_trigger_after_bare_user(trimmed: &str) -> bool {
    if could_match_exact_line(trimmed, USER_REQUEST_SECTION_HEADER) {
        return true;
    }
    if OPEN_USER_REQUEST.starts_with(trimmed) {
        return true;
    }
    if let Some(after) = trimmed.strip_prefix(OPEN_USER_REQUEST) {
        let payload = after.trim_start_matches([' ', '\t']);
        if payload.is_empty() || could_be_known_payload_for_tag(OPEN_USER_REQUEST, payload) {
            return true;
        }
    }
    for prefix in [BOT_ENVELOPE_PREFIX, WAKE_HEADER_PREFIX] {
        if prefix.starts_with(trimmed) || trimmed.starts_with(prefix) {
            return true;
        }
    }
    false
}

fn could_trigger_after_user_request_header(trimmed: &str) -> bool {
    if WAKE_HEADER_PREFIX.starts_with(trimmed) || trimmed.starts_with(WAKE_HEADER_PREFIX) {
        return true;
    }
    could_match_exact_line(trimmed, WAKE_INTRO_LINE)
}

fn could_trigger_after_remaining_children(trimmed: &str) -> bool {
    could_match_exact_line(trimmed, WAKE_FOOTER_WAIT)
        || could_match_exact_line(trimmed, WAKE_FOOTER_QUESTION_WAIT)
}

fn parse_opening_fence_line(line: &str) -> Option<(u8, usize)> {
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < bytes.len() && i < 3 && bytes[i] == b' ' {
        i += 1;
    }
    if i >= bytes.len() {
        return None;
    }
    let ch = bytes[i];
    if ch != b'`' && ch != b'~' {
        return None;
    }
    let start = i;
    while i < bytes.len() && bytes[i] == ch {
        i += 1;
    }
    let len = i - start;
    if len < 3 {
        return None;
    }
    if ch == b'`' && bytes[i..].contains(&b'`') {
        return None;
    }
    Some((ch, len))
}

fn is_closing_fence_line(line: &str, fence_char: u8, fence_len: usize) -> bool {
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < bytes.len() && i < 3 && bytes[i] == b' ' {
        i += 1;
    }
    let start = i;
    while i < bytes.len() && bytes[i] == fence_char {
        i += 1;
    }
    let len = i - start;
    if len < fence_len {
        return false;
    }
    bytes[i..].iter().all(|&b| b == b' ' || b == b'\t')
}

fn could_be_closing_fence_prefix(partial: &str, fence_char: u8, fence_len: usize) -> bool {
    let bytes = partial.as_bytes();
    let mut i = 0;
    while i < bytes.len() && i < 3 && bytes[i] == b' ' {
        i += 1;
    }
    if i == bytes.len() {
        return true;
    }
    let start = i;
    while i < bytes.len() && bytes[i] == fence_char {
        i += 1;
    }
    let run = i - start;
    if run == 0 {
        return false;
    }
    if i == bytes.len() {
        return true;
    }
    if run < fence_len {
        return false;
    }
    bytes[i..].iter().all(|&b| b == b' ' || b == b'\t')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stream_in_chunks(input: &str, chunk_size: usize) -> String {
        let mut s = StreamingAssistantSanitizer::new();
        let mut out = String::new();
        let chars: Vec<char> = input.chars().collect();
        for piece in chars.chunks(chunk_size) {
            let chunk: String = piece.iter().collect();
            out.push_str(&s.push(&chunk));
        }
        out.push_str(&s.finish());
        if s.stripped_any() {
            trim_edge_blank_lines(&out)
        } else {
            out
        }
    }

    #[test]
    fn strips_real_screenshot_synthetic_wake_turn_and_xml_tags() {
        let leaked = "\
一针见血！原因非常明确：
- 完成后我会验收两项都在且无遗漏再向你汇报。
user
<USER_REQUEST>
[Keel Bot Standalone Conversation: 研发主管 (@chief)]
You are acting directly as the dedicated Bot 研发主管 (@chief).

[User Request]
[系统唤醒 · 子任务进展回报]
以下受委派的子任务线程有新进展，请审阅并决定下一步行动：

### @fix-sidebar-bot-scroll（研发调度官）— childThreadId: sub-fbd6eb8d | status: 已完成 (done)
结果摘要：
- 修复完成，提交 `b7b415bd`。

当前仍有 2 个子任务未完结：@polish-todo-panel-ui (running)、@keel-visual-taste (running)。
如需继续等待其余子任务，简要记录进展并直接结束本轮即可（无需轮询）。
</USER_REQUEST>
<ADDITIONAL_METADATA>
The current local time is: 2026-12-16T17:13:34+08:00.
</ADDITIONAL_METADATA>";

        let expected = "一针见血！原因非常明确：\n- 完成后我会验收两项都在且无遗漏再向你汇报。";
        assert_eq!(sanitize_assistant_text(leaked), expected);

        for sz in [1, 2, 3, 7, 19] {
            assert_eq!(
                stream_in_chunks(leaked, sz),
                expected,
                "streaming mismatch at chunk_size={sz}"
            );
        }
    }

    #[test]
    fn streaming_inline_code_at_eof_never_duplicates_trailing_backticks() {
        // P0-1 regression: streaming reply ending with inline code (no trailing newline)
        for sample in [
            "修复完成，提交 `b7b415bd`",
            "请查看 ``foo``",
            "代码片段 `a` 和 `b`",
        ] {
            for sz in [1, 2, 5, 64] {
                assert_eq!(
                    stream_in_chunks(sample, sz),
                    sample,
                    "trailing backtick corruption for {sample:?} at chunk_size={sz}"
                );
            }
        }
    }

    #[test]
    fn preserves_inline_code_and_fenced_code_mentions_of_tags() {
        let prose_with_backticks = "\
收到！截图里的新 Bug（原始子任务回报与 `</USER_REQUEST>` / `<ADDITIONAL_METADATA>` 标签泄漏进主聊天）已建单。
主对话隐藏原始 `[系统唤醒 · 子任务进展回报]` 刷屏气泡。";
        assert_eq!(
            sanitize_assistant_text(prose_with_backticks),
            prose_with_backticks
        );
        assert_eq!(
            stream_in_chunks(prose_with_backticks, 3),
            prose_with_backticks
        );

        let prose_with_fence = "\
复现现场如下：
```xml
当前仍有 2 个子任务未完结：@polish-todo-panel-ui (running)。
如需继续等待其余子任务，简要记录进展并直接结束本轮即可（无需轮询）。
</USER_REQUEST>
<ADDITIONAL_METADATA>
The current local time is: 2026-12-16T17:13:34+08:00.
</ADDITIONAL_METADATA>
```
以上仅在代码块中展示，绝不应被误删。";
        assert_eq!(sanitize_assistant_text(prose_with_fence), prose_with_fence);
        assert_eq!(stream_in_chunks(prose_with_fence, 4), prose_with_fence);
    }

    #[test]
    fn preserves_plain_prose_discussing_tags_at_line_start_or_paired_inline() {
        // P0-3 regression: line-start prose, paired inline prose, and mixed backtick prose
        let cases = [
            "本次修复了 </USER_REQUEST> 和 <ADDITIONAL_METADATA> 泄漏进主聊天的问题，现已回归验绿。",
            "本次修复了 <USER_REQUEST> 和 </USER_REQUEST> 泄漏进主聊天的问题。",
            "<USER_REQUEST> 标签会在 AGY 异常续写时泄漏进主聊天，下面分三步说明修复方案：\n1. 流式清洗\n2. 落盘清洗",
            "<USER_REQUEST> 与 `</USER_REQUEST>` 泄漏已修。",
            "[系统唤醒 · 子任务进展回报] 与 [系统唤醒 · 事项评论] 均已受控。",
        ];
        for sample in cases {
            assert_eq!(sanitize_assistant_text(sample), sample, "failed full: {sample}");
            assert_eq!(stream_in_chunks(sample, 3), sample, "failed stream: {sample}");
        }
    }

    #[test]
    fn leaked_wake_summary_mentioning_backticked_close_tag_never_escapes_suppression() {
        // P0-4 regression: leaked `<USER_REQUEST>` containing a subagent summary that discusses
        // `` `</USER_REQUEST>` `` must NOT prematurely close suppression!
        let leaked = "\
主回复已完成。
user
<USER_REQUEST>
[系统唤醒 · 子任务进展回报]
以下受委派的子任务线程有新进展，请审阅并决定下一步行动：

### @fix-wake-xml-leak — status: 已完成 (done)
结果摘要：
- 修复了 `</USER_REQUEST>` 和 `<ADDITIONAL_METADATA>` 标签泄漏进主聊天的问题。
- 回归测试 323/323 全绿。

当前仍有 1 个子任务未完结：@ui (running)。
如需继续等待其余子任务，简要记录进展并直接结束本轮即可（无需轮询）。
</USER_REQUEST>
<ADDITIONAL_METADATA>
The current local time is: 2026-12-16T17:13:34+08:00.
</ADDITIONAL_METADATA>";

        assert_eq!(sanitize_assistant_text(leaked), "主回复已完成。");
        for sz in [1, 3, 11] {
            assert_eq!(stream_in_chunks(leaked, sz), "主回复已完成。");
        }
    }

    #[test]
    fn single_child_question_wake_without_footer_exits_suppression_cleanly() {
        // P0-4 regression: raw wake without XML wrapper when remaining_active is empty & has_question
        let raw_question_wake = "\
[系统唤醒 · 子任务进展回报]
以下受委派的子任务线程有新进展，请审阅并决定下一步行动：

### @worker-q（研究员）— childThreadId: sub-1 | engine: AGY | status: 等待回复 (waiting_reply)
待回复问题 (questionId: q-1)：是否使用方案 A？
候选选项：方案 A / 方案 B
→ 请调用 `reply_child(child_thread_id=\"sub-1\", question_id=\"q-1\", answer=...)` 回复该子任务；若需用户亲自拍板，可向用户说明并等待。

已向子任务回复采用方案 A，继续等待其执行结果。";

        assert_eq!(
            sanitize_assistant_text(raw_question_wake),
            "已向子任务回复采用方案 A，继续等待其执行结果。"
        );
        assert_eq!(
            stream_in_chunks(raw_question_wake, 4),
            "已向子任务回复采用方案 A，继续等待其执行结果。"
        );
    }

    #[test]
    fn strips_prefix_echo_while_preserving_real_assistant_reply() {
        let prefix_echo = "\
<USER_REQUEST>
[系统唤醒 · 子任务进展回报]
以下受委派的子任务线程有新进展，请审阅并决定下一步行动：
当前仍有 1 个子任务未完结：@ui (running)。
如需继续等待其余子任务，简要记录进展并直接结束本轮即可（无需轮询）。
</USER_REQUEST>
<ADDITIONAL_METADATA>
The current local time is: 2026-12-16T17:13:34+08:00.
</ADDITIONAL_METADATA>
<USER_SETTINGS_CHANGE>
The user changed setting Model Selection.
</USER_SETTINGS_CHANGE>

已收到 `@fix-sidebar-bot-scroll` 的交付回报，验收通过！";

        let expected = "已收到 `@fix-sidebar-bot-scroll` 的交付回报，验收通过！";
        assert_eq!(sanitize_assistant_text(prefix_echo), expected);
        assert_eq!(stream_in_chunks(prefix_echo, 2), expected);
    }

    #[test]
    fn strips_raw_wake_payload_without_xml_wrapper() {
        let raw_wake = "\
已收到并记录。
[系统唤醒 · 子任务进展回报]
以下受委派的子任务线程有新进展，请审阅并决定下一步行动：

### @worker-a — status: 已完成 (done)
结果摘要：
完成了全部单测。

当前仍有 2 个子任务未完结：@polish-todo-panel-ui (running)、@keel-visual-taste (running)。
如需继续等待其余子任务，简要记录进展并直接结束本轮即可（无需轮询）。";

        assert_eq!(sanitize_assistant_text(raw_wake), "已收到并记录。");
        assert_eq!(stream_in_chunks(raw_wake, 3), "已收到并记录。");
    }

    #[test]
    fn strips_orphan_wake_tail_and_closing_tags_with_trailing_spaces_at_eof() {
        // P1-2 regression: EOF closing tag with trailing spaces must also be stripped!
        let orphan_tail = "\
总结完毕。
当前仍有 2 个子任务未完结：@polish-todo-panel-ui (running)、@keel-visual-taste (running)。
如需继续等待其余子任务，简要记录进展并直接结束本轮即可（无需轮询）。
</USER_REQUEST>
<ADDITIONAL_METADATA>
The current local time is: 2026-12-16T17:13:34+08:00.
</ADDITIONAL_METADATA>";
        assert_eq!(sanitize_assistant_text(orphan_tail), "总结完毕。");

        let eof_ws = "完成。</USER_REQUEST>   ";
        assert_eq!(sanitize_assistant_text(eof_ws), "完成。");
        assert_eq!(stream_in_chunks(eof_ws, 3), "完成。");

        let eof_open_ws = "完成。<USER_REQUEST>   ";
        assert_eq!(sanitize_assistant_text(eof_open_ws), "完成。");
        assert_eq!(stream_in_chunks(eof_open_ws, 3), "完成。");
    }

    #[test]
    fn strips_unclosed_streaming_user_request_at_eof() {
        let unclosed =
            "先同步当前进度。\nuser\n<USER_REQUEST>\n[系统唤醒 · 子任务进展回报]\n截断未闭合";
        assert_eq!(sanitize_assistant_text(unclosed), "先同步当前进度。");
        assert_eq!(stream_in_chunks(unclosed, 3), "先同步当前进度。");
    }

    #[test]
    fn preserves_benign_user_line_and_streams_username_with_zero_buffering() {
        // P1-1 regression: lines starting with `username` / `user_id` must stream immediately
        let mut s = StreamingAssistantSanitizer::new();
        assert_eq!(s.push("user"), "");
        assert_eq!(s.push("name = \"alice\""), "username = \"alice\"");
        assert_eq!(s.finish(), "");

        let benign = "角色说明：\nuser\n表示普通终端用户，无需特殊处理。";
        assert_eq!(sanitize_assistant_text(benign), benign);
        assert_eq!(stream_in_chunks(benign, 2), benign);

        // P1-5 regression: benign `user\n[User Request]\n普通说明\n` preserves trailing newline
        let benign_two = "user\n[User Request]\n普通说明\n";
        assert_eq!(stream_in_chunks(benign_two, 4), benign_two);
    }

    #[test]
    fn handles_code_fence_inside_suppressed_user_request_block() {
        let leaked_with_inner_fence = "\
<USER_REQUEST>
[系统唤醒 · 子任务进展回报]
```xml
</USER_REQUEST>
```
</USER_REQUEST>
<ADDITIONAL_METADATA>
The current local time is: 2026-12-16T17:13:34+08:00.
</ADDITIONAL_METADATA>
这是真正的助手回复。";

        assert_eq!(
            sanitize_assistant_text(leaked_with_inner_fence),
            "这是真正的助手回复。"
        );
        assert_eq!(
            stream_in_chunks(leaked_with_inner_fence, 3),
            "这是真正的助手回复。"
        );
    }

    #[test]
    fn strips_mid_line_concatenated_user_request_and_known_single_line_metadata() {
        let glued = "任务已完成。<USER_REQUEST>\n内部注入\n</USER_REQUEST>\n<ADDITIONAL_METADATA>\nTime\n</ADDITIONAL_METADATA>";
        assert_eq!(sanitize_assistant_text(glued), "任务已完成。");
        assert_eq!(stream_in_chunks(glued, 2), "任务已完成。");

        let single_line_meta = "完成。<ADDITIONAL_METADATA>The current local time is: 2026-12-16T17:13:34+08:00.</ADDITIONAL_METADATA>";
        assert_eq!(sanitize_assistant_text(single_line_meta), "完成。");
        assert_eq!(stream_in_chunks(single_line_meta, 5), "完成。");
    }

    #[test]
    fn iterative_processor_handles_massive_repeated_tags_without_stack_overflow() {
        // P1-1 DoS regression: 5,000 repeated pairs on a single line must never overflow the stack
        let repeated = "<USER_REQUEST>[User Request]</USER_REQUEST>".repeat(5_000);
        assert_eq!(sanitize_assistant_text(&repeated), "");
    }

    #[test]
    fn split_crlf_across_chunks_does_not_double_newlines() {
        // P2-2 regression
        let mut s = StreamingAssistantSanitizer::new();
        let mut out = String::new();
        out.push_str(&s.push("第一行\r"));
        out.push_str(&s.push("\n第二行"));
        out.push_str(&s.finish());
        assert_eq!(out, "第一行\n第二行");
    }

    #[test]
    fn collapses_blank_lines_around_stripped_middle_envelope() {
        // P1-5 regression: no triple-newline bloat when stripping a middle steer echo
        let middle = "第一段。\n\n<USER_REQUEST>\nsteer\n</USER_REQUEST>\n\n第二段。";
        assert_eq!(sanitize_assistant_text(middle), "第一段。\n\n第二段。");
        assert_eq!(stream_in_chunks(middle, 3), "第一段。\n\n第二段。");
    }

    #[test]
    fn normal_streaming_prose_has_zero_buffering_delay() {
        let mut s = StreamingAssistantSanitizer::new();
        assert_eq!(s.push("你好"), "你好");
        assert_eq!(s.push("，这是"), "，这是");
        assert_eq!(s.push("流式输出。"), "流式输出。");
        assert_eq!(s.finish(), "");
    }

    #[test]
    fn round2_p1_regressions_metadata_after_reply_child_glued_close_and_inline_known_payload() {
        // P1-2a: single-child question wake followed by `<ADDITIONAL_METADATA>` + real reply
        let after_meta = "\
[系统唤醒 · 子任务进展回报]
以下受委派的子任务线程有新进展，请审阅并决定下一步行动：

### @worker-q — childThreadId: sub-1 | status: 等待回复 (waiting_reply)
待回复问题 (questionId: q-1)：继续吗？
→ 请调用 `reply_child(child_thread_id=\"sub-1\", question_id=\"q-1\", answer=...)` 回复该子任务；若需用户亲自拍板，可向用户说明并等待。
<ADDITIONAL_METADATA>
The current local time is: 2026-12-16T17:13:34+08:00.
</ADDITIONAL_METADATA>

已向子任务回复采用方案 A。";
        assert_eq!(
            sanitize_assistant_text(after_meta),
            "已向子任务回复采用方案 A。"
        );
        assert_eq!(stream_in_chunks(after_meta, 4), "已向子任务回复采用方案 A。");

        // P1-2b: single-child question wake followed by prose starting with `<USER_REQUEST> 标签...`
        let after_prose = "\
[系统唤醒 · 子任务进展回报]
以下受委派的子任务线程有新进展，请审阅并决定下一步行动：

### @worker-q — childThreadId: sub-1 | status: 等待回复 (waiting_reply)
→ 请调用 `reply_child(child_thread_id=\"sub-1\", question_id=\"q-1\", answer=...)` 回复该子任务；若需用户亲自拍板，可向用户说明并等待。

<USER_REQUEST> 标签泄漏问题已回复给子任务处理。";
        assert_eq!(
            sanitize_assistant_text(after_prose),
            "<USER_REQUEST> 标签泄漏问题已回复给子任务处理。"
        );
        assert_eq!(
            stream_in_chunks(after_prose, 5),
            "<USER_REQUEST> 标签泄漏问题已回复给子任务处理。"
        );

        // P1-3: `SuppressWakePayload` encountering glued `</USER_REQUEST><ADDITIONAL_METADATA>`
        let glued_close = "\
已收到。
[系统唤醒 · 子任务进展回报]
以下受委派的子任务线程有新进展，请审阅并决定下一步行动：
如需继续等待其余子任务，简要记录进展并直接结束本轮即可（无需轮询）。</USER_REQUEST><ADDITIONAL_METADATA>
The current local time is: 2026-12-16T17:13:34+08:00.
</ADDITIONAL_METADATA>";
        assert_eq!(sanitize_assistant_text(glued_close), "已收到。");
        assert_eq!(stream_in_chunks(glued_close, 3), "已收到。");

        // P1-5: mid-line glued `<TAG><known payload>` spanning multiple lines or unclosed at EOF
        let glued_multiline = "任务已完成。<USER_REQUEST>[系统唤醒 · 子任务进展回报]\n内容\n</USER_REQUEST>";
        assert_eq!(sanitize_assistant_text(glued_multiline), "任务已完成。");
        assert_eq!(stream_in_chunks(glued_multiline, 4), "任务已完成。");

        let glued_eof = "任务已完成。<ADDITIONAL_METADATA>The current local time is: 2026-12-16";
        assert_eq!(sanitize_assistant_text(glued_eof), "任务已完成。");
        assert_eq!(stream_in_chunks(glued_eof, 4), "任务已完成。");

        // P2-1: escaped tag right after closing inline backtick
        let escaped_after_code = "示例 `code`\\</USER_REQUEST>";
        assert_eq!(
            sanitize_assistant_text(escaped_after_code),
            escaped_after_code
        );
        assert_eq!(stream_in_chunks(escaped_after_code, 3), escaped_after_code);
    }

    #[test]
    fn round3_p1_regressions_long_confirmed_lines_backtick_in_inline_payload_and_glued_footer() {
        // P1-1a: >256 UTF-8 byte Chinese wake footer line streamed incrementally must never leak
        let long_title = "修复左侧栏列表截断并支持折叠收起与多路并发子任务状态同步的完整方案验证说明";
        let long_comment_footer = format!(
            "已处理完毕。\n请结合当前上下文处理此评论；如需更新事项状态或补充记录请调用 `bot_todo(update)`，并在主聊天给出简短回复（可引用 [{long_title}](keel://todo/42)）。"
        );
        assert!(long_comment_footer.len() > 280);
        assert_eq!(sanitize_assistant_text(&long_comment_footer), "已处理完毕。");
        assert_eq!(stream_in_chunks(&long_comment_footer, 7), "已处理完毕。");

        // P1-1b: >256B `<USER_REQUEST>[Attached Local Paths...]` mid-line & backtick in `<ADDITIONAL_METADATA>`
        let long_path = "/Users/dev/keel/".to_string() + &"nested_dir/".repeat(25) + "shot.png";
        let glued_long = format!(
            "任务已完成。<USER_REQUEST>[Attached Local Paths & Images: {long_path}]\n内部说明\n</USER_REQUEST>"
        );
        assert_eq!(sanitize_assistant_text(&glued_long), "任务已完成。");
        assert_eq!(stream_in_chunks(&glued_long, 9), "任务已完成。");

        let glued_meta_backtick =
            "任务已完成。<ADDITIONAL_METADATA>The user has uploaded `a.png`.\n</ADDITIONAL_METADATA>";
        assert_eq!(sanitize_assistant_text(glued_meta_backtick), "任务已完成。");
        assert_eq!(stream_in_chunks(glued_meta_backtick, 5), "任务已完成。");

        // P1-2: comment/decision `starts_with` footer glued to `</USER_REQUEST><ADDITIONAL_METADATA>`
        let glued_comment_wake = "\
已处理评论。
[系统唤醒 · 事项评论]
事项 #12（修复泄漏）收到主人新评论：
请结合当前上下文处理此评论；如需更新事项状态或补充记录请调用 `bot_todo(update)`，并在主聊天给出简短回复（可引用 [修复泄漏](keel://todo/12)）。</USER_REQUEST><ADDITIONAL_METADATA>
The current local time is: 2026-12-16T17:13:34+08:00.
</ADDITIONAL_METADATA>";
        assert_eq!(sanitize_assistant_text(glued_comment_wake), "已处理评论。");
        assert_eq!(stream_in_chunks(glued_comment_wake, 4), "已处理评论。");

        // P2-3: `reply_child` followed immediately by glued `</USER_REQUEST><ADDITIONAL_METADATA>`
        let reply_child_glued = "\
[系统唤醒 · 子任务进展回报]
以下受委派的子任务线程有新进展，请审阅并决定下一步行动：
→ 请调用 `reply_child(child_thread_id=\"sub-1\", question_id=\"q-1\", answer=...)` 回复该子任务；若需用户亲自拍板，可向用户说明并等待。
</USER_REQUEST><ADDITIONAL_METADATA>
The current local time is: 2026-12-16T17:13:34+08:00.
</ADDITIONAL_METADATA>
已回复子任务。";
        assert_eq!(sanitize_assistant_text(reply_child_glued), "已回复子任务。");
        assert_eq!(stream_in_chunks(reply_child_glued, 4), "已回复子任务。");

        // Final-gate P1-1 regression: single-child `reply_child` wake followed by prose starting
        // with `</USER_REQUEST> 标签...` split right at `>` MUST NOT lock into `SuppressWakePayload`!
        let reply_child_prose = "\
[系统唤醒 · 子任务进展回报]
以下受委派的子任务线程有新进展，请审阅并决定下一步行动：
→ 请调用 `reply_child(child_thread_id=\"sub-1\", question_id=\"q-1\", answer=...)` 回复该子任务；若需用户亲自拍板，可向用户说明并等待。

</USER_REQUEST> 标签泄漏已回复子任务处理。
后续正文完整保留。";
        let expected_prose = "</USER_REQUEST> 标签泄漏已回复子任务处理。\n后续正文完整保留。";
        assert_eq!(sanitize_assistant_text(reply_child_prose), expected_prose);
        for sz in [1, 3, 5, 15] {
            assert_eq!(
                stream_in_chunks(reply_child_prose, sz),
                expected_prose,
                "SuppressWakeMaybeDone chunk_size={sz}"
            );
        }

        // P2-1 regression: orphan comment footer in Normal mode glued to `</USER_REQUEST><ADDITIONAL_METADATA>`
        let orphan_glued_footer = "\
已处理评论。
请结合当前上下文处理此评论；如需更新事项状态或补充记录请调用 `bot_todo(update)`，并在主聊天给出简短回复（可引用 [修复](keel://todo/12)）。</USER_REQUEST><ADDITIONAL_METADATA>
The current local time is: 2026-12-16T17:13:34+08:00.
</ADDITIONAL_METADATA>";
        assert_eq!(sanitize_assistant_text(orphan_glued_footer), "已处理评论。");
        assert_eq!(stream_in_chunks(orphan_glued_footer, 5), "已处理评论。");
    }

    #[test]
    fn strips_legacy_empty_turn_placeholder_without_corrupting_normal_prose() {
        assert!(is_legacy_empty_turn_placeholder("（本轮未返回文本内容）"));
        assert!(is_legacy_empty_turn_placeholder("  （本轮未返回文本内容）\n"));
        assert!(is_legacy_empty_turn_placeholder("(本轮未返回文本内容)"));
        assert_eq!(sanitize_assistant_text("（本轮未返回文本内容）"), "");
        assert_eq!(sanitize_assistant_text("  (本轮未返回文本内容)\r\n "), "");

        let prose = "已移除「（本轮未返回文本内容）」占位文案并补齐单测。";
        assert!(!is_legacy_empty_turn_placeholder(prose));
        assert_eq!(sanitize_assistant_text(prose), prose);

        let wake_plus_legacy = "\
[系统唤醒 · 子任务进展回报]
以下受委派的子任务线程有新进展，请审阅并决定下一步行动：
如需继续等待其余子任务，简要记录进展并直接结束本轮即可（无需轮询）。
（本轮未返回文本内容）";
        assert_eq!(sanitize_assistant_text(wake_plus_legacy), "");
    }
}
