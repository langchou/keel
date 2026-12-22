use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Component, Path, PathBuf};

/// Compiled glob token within a single path segment (never matches `/`).
#[derive(Debug, Clone)]
enum GlobToken {
    Literal(char),
    AnyChar,
    Star,
    CharClass {
        negated: bool,
        ranges: Vec<(char, char)>,
        chars: Vec<char>,
    },
}

#[derive(Debug, Clone)]
enum SegmentPattern {
    DoubleStar,
    Glob(Vec<GlobToken>),
}

#[derive(Debug, Clone)]
struct IgnoreRule {
    negated: bool,
    dir_only: bool,
    anchored: bool,
    segments: Vec<SegmentPattern>,
}

impl IgnoreRule {
    fn parse(raw_line: &str) -> Option<Self> {
        let mut line = raw_line.trim_end_matches('\r');
        line = strip_unescaped_trailing_spaces(line);
        if line.is_empty() {
            return None;
        }

        // Unescaped `#` starts a comment line.
        if line.starts_with('#') {
            return None;
        }

        let mut negated = false;
        if let Some(rest) = line.strip_prefix('!') {
            negated = true;
            line = rest;
        }
        if line.is_empty() {
            return None;
        }

        // Trailing unescaped `/` marks a directory-only rule.
        let mut dir_only = false;
        while let Some(stripped) = strip_unescaped_trailing_slash(line) {
            dir_only = true;
            line = stripped;
        }
        if line.is_empty() {
            return None;
        }

        // Leading `/` or any remaining internal `/` anchors the rule to its `.gitignore` directory.
        let mut anchored = false;
        if let Some(rest) = line.strip_prefix('/') {
            anchored = true;
            line = rest;
        }
        if line.is_empty() {
            return None;
        }

        let raw_segments = split_unescaped_slashes(line);
        if raw_segments.is_empty() {
            return None;
        }
        if raw_segments.len() > 1 {
            anchored = true;
        }

        let mut segments: Vec<SegmentPattern> = Vec::with_capacity(raw_segments.len());
        for seg in raw_segments {
            if seg.is_empty() {
                continue;
            }
            if seg == "**" {
                // Collapse consecutive `**` segments into one.
                if !matches!(segments.last(), Some(SegmentPattern::DoubleStar)) {
                    segments.push(SegmentPattern::DoubleStar);
                }
            } else {
                segments.push(SegmentPattern::Glob(compile_segment_glob(seg)));
            }
        }

        if segments.is_empty() {
            return None;
        }

        Some(Self {
            negated,
            dir_only,
            anchored,
            segments,
        })
    }

    fn matches(&self, rel_segments: &[&str], is_dir: bool) -> bool {
        if rel_segments.is_empty() {
            return false;
        }
        if self.dir_only && !is_dir {
            return false;
        }

        if !self.anchored && self.segments.len() == 1 {
            return match &self.segments[0] {
                SegmentPattern::DoubleStar => true,
                SegmentPattern::Glob(tokens) => {
                    let basename = rel_segments[rel_segments.len() - 1];
                    match_glob_tokens(tokens, basename)
                }
            };
        }

        match_segment_patterns(&self.segments, rel_segments)
    }
}

/// Zero-dependency native `.gitignore` matcher supporting:
/// - `#` comments, escaped `\#` / `\!` / `\ `
/// - `!` negation (respecting Git's rule that files inside an ignored parent dir stay ignored)
/// - trailing `/` directory-only rules & leading/internal `/` anchored rules
/// - `*`, `?`, `[a-z]` character classes, and `**` multi-segment globbing
/// - `.git/info/exclude` + nested `.gitignore` directory hierarchy via `enter_dir`
#[derive(Debug, Clone)]
pub struct GitIgnoreMatcher {
    exclude_rules: Vec<IgnoreRule>,
    dir_rules: HashMap<String, Vec<IgnoreRule>>,
    loaded_dirs: HashSet<String>,
}

impl GitIgnoreMatcher {
    /// Create a matcher rooted at `root`, loading `<root>/.git/info/exclude` (including linked
    /// git worktrees) and `<root>/.gitignore`.
    pub fn from_root(root: &Path) -> Self {
        let mut matcher = Self {
            exclude_rules: Vec::new(),
            dir_rules: HashMap::new(),
            loaded_dirs: HashSet::new(),
        };

        for exclude_path in resolve_git_exclude_paths(root) {
            if let Ok(content) = fs::read_to_string(&exclude_path) {
                matcher.exclude_rules.extend(parse_gitignore_rules(&content));
            }
        }

        matcher.loaded_dirs.insert(String::new());
        let root_gitignore = root.join(".gitignore");
        if root_gitignore.is_file() {
            if let Ok(content) = fs::read_to_string(&root_gitignore) {
                let rules = parse_gitignore_rules(&content);
                if !rules.is_empty() {
                    matcher.dir_rules.insert(String::new(), rules);
                }
            }
        }

        matcher
    }

    /// Construct an in-memory matcher from root `.gitignore` text (useful for unit tests).
    pub fn from_rules_str(content: &str) -> Self {
        let mut dir_rules = HashMap::new();
        let rules = parse_gitignore_rules(content);
        if !rules.is_empty() {
            dir_rules.insert(String::new(), rules);
        }
        let mut loaded_dirs = HashSet::new();
        loaded_dirs.insert(String::new());
        Self {
            exclude_rules: Vec::new(),
            dir_rules,
            loaded_dirs,
        }
    }

    /// Register nested `.gitignore` rules for `abs_dir` scoped to `rel_dir` during recursive tree
    /// walks. Idempotent: calling twice for the same directory is a cheap no-op, and sibling
    /// directories never leak rules into each other.
    pub fn enter_dir(&mut self, abs_dir: &Path, rel_dir: &Path) {
        let rel_key = normalize_rel_path(rel_dir);
        if !self.loaded_dirs.insert(rel_key.clone()) {
            return;
        }
        let gitignore_path = abs_dir.join(".gitignore");
        if gitignore_path.is_file() {
            if let Ok(content) = fs::read_to_string(&gitignore_path) {
                let rules = parse_gitignore_rules(&content);
                if !rules.is_empty() {
                    self.dir_rules.insert(rel_key, rules);
                }
            }
        }
    }

    /// Returns `true` if `rel_path` (relative to the repository root) is ignored under the loaded
    /// `.git/info/exclude` and `.gitignore` hierarchy.
    pub fn is_ignored(&self, rel_path: &Path, is_dir: bool) -> bool {
        let normalized = normalize_rel_path(rel_path);
        if normalized.is_empty() {
            return false;
        }
        let segs: Vec<&str> = normalized.split('/').filter(|s| !s.is_empty()).collect();
        if segs.is_empty() {
            return false;
        }

        // Per Git semantics, if any ancestor directory is ignored, descendants cannot be re-included.
        for depth in 1..segs.len() {
            if self.is_entry_directly_ignored(&segs[..depth], true) {
                return true;
            }
        }

        self.is_entry_directly_ignored(&segs, is_dir)
    }

    fn is_entry_directly_ignored(&self, segs: &[&str], is_dir: bool) -> bool {
        let mut ignored = false;

        // 1. Lowest precedence: `.git/info/exclude` (root scope)
        for rule in &self.exclude_rules {
            if rule.matches(segs, is_dir) {
                ignored = !rule.negated;
            }
        }

        // 2. Root `.gitignore`
        if let Some(root_rules) = self.dir_rules.get("") {
            for rule in root_rules {
                if rule.matches(segs, is_dir) {
                    ignored = !rule.negated;
                }
            }
        }

        // 3. Nested `.gitignore` files from shallowest ancestor to immediate parent directory
        if segs.len() > 1 && self.dir_rules.len() > usize::from(self.dir_rules.contains_key("")) {
            let mut prefix = String::new();
            for depth in 1..segs.len() {
                if depth > 1 {
                    prefix.push('/');
                }
                prefix.push_str(segs[depth - 1]);
                if let Some(nested_rules) = self.dir_rules.get(&prefix) {
                    let sub_segs = &segs[depth..];
                    for rule in nested_rules {
                        if rule.matches(sub_segs, is_dir) {
                            ignored = !rule.negated;
                        }
                    }
                }
            }
        }

        ignored
    }
}

fn parse_gitignore_rules(content: &str) -> Vec<IgnoreRule> {
    content.lines().filter_map(IgnoreRule::parse).collect()
}

fn resolve_git_exclude_paths(root: &Path) -> Vec<PathBuf> {
    let dot_git = root.join(".git");
    if dot_git.is_dir() {
        let p = dot_git.join("info").join("exclude");
        return if p.is_file() { vec![p] } else { Vec::new() };
    }

    // Support linked git worktrees where `.git` is a text file (`gitdir: <path>`).
    if dot_git.is_file() {
        if let Ok(raw) = fs::read_to_string(&dot_git) {
            if let Some(gitdir_str) = raw
                .lines()
                .next()
                .and_then(|l| l.trim().strip_prefix("gitdir:"))
            {
                let gitdir_raw = PathBuf::from(gitdir_str.trim());
                let gitdir = if gitdir_raw.is_absolute() {
                    gitdir_raw
                } else {
                    root.join(gitdir_raw)
                };

                let mut paths = Vec::new();
                // Common git dir exclude (shared repo `.git/info/exclude`) first, then per-worktree.
                let commondir_file = gitdir.join("commondir");
                if let Ok(common_raw) = fs::read_to_string(&commondir_file) {
                    let c_trimmed = common_raw.trim();
                    if !c_trimmed.is_empty() {
                        let c_path = PathBuf::from(c_trimmed);
                        let common_dir = if c_path.is_absolute() {
                            c_path
                        } else {
                            gitdir.join(c_path)
                        };
                        let common_exclude = common_dir.join("info").join("exclude");
                        if common_exclude.is_file() {
                            paths.push(common_exclude);
                        }
                    }
                }
                let wt_exclude = gitdir.join("info").join("exclude");
                if wt_exclude.is_file() && !paths.contains(&wt_exclude) {
                    paths.push(wt_exclude);
                }
                return paths;
            }
        }
    }

    Vec::new()
}

fn normalize_rel_path(path: &Path) -> String {
    let mut parts = Vec::new();
    for comp in path.components() {
        if let Component::Normal(seg) = comp {
            let s = seg.to_string_lossy();
            for sub in s.split(['/', '\\']) {
                if !sub.is_empty() && sub != "." {
                    parts.push(sub.to_string());
                }
            }
        }
    }
    parts.join("/")
}

fn count_preceding_backslashes(bytes: &[u8], idx: usize) -> usize {
    let mut count = 0usize;
    let mut i = idx;
    while i > 0 && bytes[i - 1] == b'\\' {
        count += 1;
        i -= 1;
    }
    count
}

fn strip_unescaped_trailing_spaces(s: &str) -> &str {
    let bytes = s.as_bytes();
    let mut end = bytes.len();
    while end > 0 && bytes[end - 1] == b' ' {
        if count_preceding_backslashes(bytes, end - 1) % 2 == 1 {
            break;
        }
        end -= 1;
    }
    &s[..end]
}

fn strip_unescaped_trailing_slash(s: &str) -> Option<&str> {
    let bytes = s.as_bytes();
    if bytes.is_empty() || bytes[bytes.len() - 1] != b'/' {
        return None;
    }
    if count_preceding_backslashes(bytes, bytes.len() - 1) % 2 == 1 {
        return None;
    }
    Some(&s[..bytes.len() - 1])
}

fn split_unescaped_slashes(s: &str) -> Vec<&str> {
    let bytes = s.as_bytes();
    let mut out = Vec::new();
    let mut start = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'/' && count_preceding_backslashes(bytes, i).is_multiple_of(2) {
            out.push(&s[start..i]);
            start = i + 1;
        }
        i += 1;
    }
    out.push(&s[start..]);
    out
}

fn compile_segment_glob(pattern: &str) -> Vec<GlobToken> {
    let chars: Vec<char> = pattern.chars().collect();
    let mut tokens = Vec::with_capacity(chars.len());
    let mut i = 0usize;

    while i < chars.len() {
        match chars[i] {
            '\\' => {
                if i + 1 < chars.len() {
                    tokens.push(GlobToken::Literal(chars[i + 1]));
                    i += 2;
                } else {
                    tokens.push(GlobToken::Literal('\\'));
                    i += 1;
                }
            }
            '*' => {
                if !matches!(tokens.last(), Some(GlobToken::Star)) {
                    tokens.push(GlobToken::Star);
                }
                i += 1;
            }
            '?' => {
                tokens.push(GlobToken::AnyChar);
                i += 1;
            }
            '[' => {
                if let Some((token, next_i)) = parse_char_class(&chars, i) {
                    tokens.push(token);
                    i = next_i;
                } else {
                    tokens.push(GlobToken::Literal('['));
                    i += 1;
                }
            }
            ch => {
                tokens.push(GlobToken::Literal(ch));
                i += 1;
            }
        }
    }

    tokens
}

fn parse_char_class(chars: &[char], open_idx: usize) -> Option<(GlobToken, usize)> {
    let mut i = open_idx + 1;
    if i >= chars.len() {
        return None;
    }

    let mut negated = false;
    if matches!(chars[i], '!' | '^') {
        negated = true;
        i += 1;
    }

    let mut ranges = Vec::new();
    let mut singles = Vec::new();
    let mut first = true;

    while i < chars.len() {
        if chars[i] == ']' && !first {
            return Some((
                GlobToken::CharClass {
                    negated,
                    ranges,
                    chars: singles,
                },
                i + 1,
            ));
        }
        first = false;

        let ch = if chars[i] == '\\' && i + 1 < chars.len() {
            i += 2;
            chars[i - 1]
        } else {
            let c = chars[i];
            i += 1;
            c
        };

        if i + 1 < chars.len() && chars[i] == '-' && chars[i + 1] != ']' {
            i += 1; // skip '-'
            let end_ch = if chars[i] == '\\' && i + 1 < chars.len() {
                i += 2;
                chars[i - 1]
            } else {
                let c = chars[i];
                i += 1;
                c
            };
            if ch <= end_ch {
                ranges.push((ch, end_ch));
            } else {
                ranges.push((end_ch, ch));
            }
        } else {
            singles.push(ch);
        }
    }

    None
}

/// Non-backtracking O(P * T) glob matcher for a single path segment.
fn match_glob_tokens(tokens: &[GlobToken], text: &str) -> bool {
    let tchars: Vec<char> = text.chars().collect();
    let (mut ti, mut pi) = (0usize, 0usize);
    let mut star_pi: Option<usize> = None;
    let mut star_ti: usize = 0;

    while ti < tchars.len() {
        if pi < tokens.len() {
            match &tokens[pi] {
                GlobToken::Star => {
                    star_pi = Some(pi);
                    star_ti = ti;
                    pi += 1;
                    continue;
                }
                GlobToken::AnyChar => {
                    ti += 1;
                    pi += 1;
                    continue;
                }
                GlobToken::Literal(c) if *c == tchars[ti] => {
                    ti += 1;
                    pi += 1;
                    continue;
                }
                GlobToken::CharClass {
                    negated,
                    ranges,
                    chars,
                } => {
                    let ch = tchars[ti];
                    let in_set = chars.contains(&ch)
                        || ranges.iter().any(|&(lo, hi)| ch >= lo && ch <= hi);
                    let matched = if *negated { !in_set } else { in_set };
                    if matched {
                        ti += 1;
                        pi += 1;
                        continue;
                    }
                }
                _ => {}
            }
        }

        if let Some(sp) = star_pi {
            star_ti += 1;
            ti = star_ti;
            pi = sp + 1;
        } else {
            return false;
        }
    }

    while pi < tokens.len() && matches!(tokens[pi], GlobToken::Star) {
        pi += 1;
    }

    pi == tokens.len()
}

/// Non-backtracking O(P * S) segment matcher handling `**` per `man gitignore`:
/// - Leading `**/` or internal `/**/` matches 0 or more segments.
/// - Trailing `/**` (when preceded by at least one segment, e.g. `abc/**`) matches 1 or more
///   segments inside `abc/` without matching `abc` itself.
fn match_segment_patterns(patterns: &[SegmentPattern], path_segs: &[&str]) -> bool {
    let p_len = patterns.len();
    let s_len = path_segs.len();

    // `dp[si]` = whether `patterns[..pi]` matches `path_segs[..si]`.
    let mut dp = vec![false; s_len + 1];
    dp[0] = true;

    for (pi, pat) in patterns.iter().enumerate() {
        let mut next = vec![false; s_len + 1];
        match pat {
            SegmentPattern::DoubleStar => {
                let is_trailing_after_prefix = pi + 1 == p_len && p_len >= 2;
                if is_trailing_after_prefix {
                    // Must consume at least 1 segment (`abc/**` matches `abc/x`, not `abc`).
                    let mut seen_prev = false;
                    for si in 0..=s_len {
                        if seen_prev {
                            next[si] = true;
                        }
                        if dp[si] {
                            seen_prev = true;
                        }
                    }
                } else {
                    // Matches 0 or more segments.
                    let mut seen = false;
                    for si in 0..=s_len {
                        if dp[si] {
                            seen = true;
                        }
                        next[si] = seen;
                    }
                }
            }
            SegmentPattern::Glob(tokens) => {
                for si in 0..s_len {
                    if dp[si] && match_glob_tokens(tokens, path_segs[si]) {
                        next[si + 1] = true;
                    }
                }
            }
        }
        dp = next;
    }

    dp[s_len]
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn test_comments_escapes_trailing_spaces_and_negation() {
        let matcher = GitIgnoreMatcher::from_rules_str(
            r#"
# Full line comment
   
\#literal_hash.txt
\!literal_bang.txt
trailing_space\ 
*.log
!important.log
"#,
        );

        assert!(!matcher.is_ignored(Path::new("# Full line comment"), false));
        assert!(matcher.is_ignored(Path::new("#literal_hash.txt"), false));
        assert!(matcher.is_ignored(Path::new("!literal_bang.txt"), false));
        assert!(matcher.is_ignored(Path::new("trailing_space "), false));
        assert!(!matcher.is_ignored(Path::new("trailing_space"), false));

        assert!(matcher.is_ignored(Path::new("app.log"), false));
        assert!(matcher.is_ignored(Path::new("nested/app.log"), false));
        assert!(!matcher.is_ignored(Path::new("important.log"), false));
        assert!(!matcher.is_ignored(Path::new("nested/important.log"), false));
    }

    #[test]
    fn test_anchored_and_directory_only_and_double_star_globs() {
        let matcher = GitIgnoreMatcher::from_rules_str(
            r#"
/root_only.txt
build/
docs/*.html
**/generated/**
a/**/z.rs
file?.txt
item[0-9].dat
logs/**
!logs/keep.txt
"#,
        );

        // Anchored rule
        assert!(matcher.is_ignored(Path::new("root_only.txt"), false));
        assert!(!matcher.is_ignored(Path::new("sub/root_only.txt"), false));

        // Directory-only rule (`build/`)
        assert!(matcher.is_ignored(Path::new("build"), true));
        assert!(matcher.is_ignored(Path::new("pkg/build"), true));
        assert!(!matcher.is_ignored(Path::new("build"), false));
        assert!(matcher.is_ignored(Path::new("build/output.js"), false));

        // Internal slash anchors relative to base (`docs/*.html`)
        assert!(matcher.is_ignored(Path::new("docs/index.html"), false));
        assert!(!matcher.is_ignored(Path::new("docs/sub/index.html"), false));
        assert!(!matcher.is_ignored(Path::new("other/docs/index.html"), false));

        // `**` multi-segment globs
        assert!(!matcher.is_ignored(Path::new("generated"), true));
        assert!(matcher.is_ignored(Path::new("generated/a.ts"), false));
        assert!(matcher.is_ignored(Path::new("src/generated/nested/b.ts"), false));

        assert!(matcher.is_ignored(Path::new("a/z.rs"), false));
        assert!(matcher.is_ignored(Path::new("a/x/z.rs"), false));
        assert!(matcher.is_ignored(Path::new("a/x/y/z.rs"), false));
        assert!(!matcher.is_ignored(Path::new("b/a/z.rs"), false));

        // `?` and character classes
        assert!(matcher.is_ignored(Path::new("file1.txt"), false));
        assert!(!matcher.is_ignored(Path::new("file12.txt"), false));
        assert!(matcher.is_ignored(Path::new("item7.dat"), false));
        assert!(!matcher.is_ignored(Path::new("itemx.dat"), false));

        // `logs/**` ignores files inside `logs/` without ignoring `logs` dir itself,
        // so `!logs/keep.txt` re-includes `logs/keep.txt`!
        assert!(!matcher.is_ignored(Path::new("logs"), true));
        assert!(matcher.is_ignored(Path::new("logs/error.txt"), false));
        assert!(!matcher.is_ignored(Path::new("logs/keep.txt"), false));
    }

    #[test]
    fn test_cannot_reinclude_inside_ignored_parent_dir() {
        let matcher = GitIgnoreMatcher::from_rules_str(
            r#"
dist/
!dist/keep.js
"#,
        );
        assert!(matcher.is_ignored(Path::new("dist"), true));
        assert!(matcher.is_ignored(Path::new("dist/keep.js"), false));
    }

    #[test]
    fn test_nested_gitignore_and_git_info_exclude_hierarchy() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();

        fs::create_dir_all(root.join(".git/info")).unwrap();
        fs::create_dir_all(root.join("pkg-a/sub")).unwrap();
        fs::create_dir_all(root.join("pkg-b")).unwrap();

        fs::write(root.join(".git/info/exclude"), "*.local\nsecret.txt\n").unwrap();
        fs::write(root.join(".gitignore"), "*.log\n!secret.txt\n").unwrap();
        fs::write(root.join("pkg-a/.gitignore"), "!debug.log\n*.gen\n").unwrap();

        let mut matcher = GitIgnoreMatcher::from_root(root);

        // `.git/info/exclude` applies, while root `.gitignore` can negate it
        assert!(matcher.is_ignored(Path::new("notes.local"), false));
        assert!(!matcher.is_ignored(Path::new("secret.txt"), false));
        assert!(matcher.is_ignored(Path::new("root.log"), false));

        // Enter nested directories
        matcher.enter_dir(&root.join("pkg-a"), Path::new("pkg-a"));
        matcher.enter_dir(&root.join("pkg-b"), Path::new("pkg-b"));

        // `pkg-a/.gitignore` un-ignores `debug.log` and ignores `*.gen`
        assert!(!matcher.is_ignored(Path::new("pkg-a/debug.log"), false));
        assert!(!matcher.is_ignored(Path::new("pkg-a/sub/debug.log"), false));
        assert!(matcher.is_ignored(Path::new("pkg-a/other.log"), false));
        assert!(matcher.is_ignored(Path::new("pkg-a/schema.gen"), false));

        // Sibling `pkg-b` does NOT inherit `pkg-a/.gitignore`!
        assert!(matcher.is_ignored(Path::new("pkg-b/debug.log"), false));
        assert!(!matcher.is_ignored(Path::new("pkg-b/schema.gen"), false));
    }
}
