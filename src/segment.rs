use std::cell::OnceCell;
use std::collections::BTreeSet;
use std::path::Path;

use anyhow::{Result, anyhow};
use serde::{Deserialize, Serialize};

use crate::git::{Head, Repo};
use crate::issue::{Issue, Issues};
use crate::paths;
use crate::payload::Session;
use crate::theme::Role;

/// Issue titles run long; the id carries the meaning, the words are a reminder.
const TITLE_WORDS: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Segment {
    Directory,
    Worktree,
    Branch,
    Changes,
    Issue,
    Focus,
    Session,
    Model,
    Context,
    Cost,
}

impl Segment {
    pub const ALL: [Segment; 10] = [
        Segment::Directory,
        Segment::Worktree,
        Segment::Branch,
        Segment::Changes,
        Segment::Issue,
        Segment::Focus,
        Segment::Session,
        Segment::Model,
        Segment::Context,
        Segment::Cost,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Segment::Directory => "directory",
            Segment::Worktree => "worktree",
            Segment::Branch => "branch",
            Segment::Changes => "changes",
            Segment::Issue => "issue",
            Segment::Focus => "focus",
            Segment::Session => "session",
            Segment::Model => "model",
            Segment::Context => "context",
            Segment::Cost => "cost",
        }
    }

    /// How the TUI titles the segment; `name` is what the config says.
    pub fn label(self) -> &'static str {
        match self {
            Segment::Directory => "Directory",
            Segment::Worktree => "Worktree",
            Segment::Branch => "Branch",
            Segment::Changes => "Changes",
            Segment::Issue => "Current issue",
            Segment::Focus => "Current focus",
            Segment::Session => "Session",
            Segment::Model => "Model",
            Segment::Context => "Context",
            Segment::Cost => "Cost",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Segment::Directory => "Working directory, relative to the repository",
            Segment::Worktree => "Repository, plus the linked worktree you are in",
            Segment::Branch => "Current branch, or the commit when detached",
            Segment::Changes => "Changed files, or a check when the tree is clean",
            Segment::Issue => "Issues the agent set with `statusmaxxx issue set`",
            Segment::Focus => "The issue the agent set, or the linked worktree it works in",
            Segment::Session => "Session's name, or the short id",
            Segment::Model => "Model the agent reports",
            Segment::Context => "Context window used",
            Segment::Cost => "Session cost the agent reports",
        }
    }

    /// This segment has a glyph to draw when icons are on.
    pub fn has_icon(self) -> bool {
        !self.icon(IconFont::Nerd).is_empty()
    }

    /// The segment's glyph in `font`; `""` for `IconFont::None` and for
    /// segments whose text already is the mark (`±3`, `✓`, `$1.50`).
    pub fn icon(self, font: IconFont) -> &'static str {
        match font {
            IconFont::Nerd => match self {
                Segment::Directory => "\u{f07b}",
                Segment::Worktree => "\u{f401}",
                Segment::Branch => "\u{e725}",
                Segment::Changes => "",
                Segment::Issue => "\u{f41b}",
                Segment::Focus => "\u{f140}",
                Segment::Session => "\u{f120}",
                Segment::Model => "\u{f06a9}",
                Segment::Context => "\u{f200}",
                Segment::Cost => "",
            },
            IconFont::Unicode => match self {
                Segment::Directory => "⌂",
                Segment::Worktree => "⧉",
                Segment::Branch => "⎇",
                Segment::Changes => "",
                Segment::Issue => "◉",
                Segment::Focus => "◎",
                Segment::Session => "❯",
                Segment::Model => "✦",
                Segment::Context => "◔",
                Segment::Cost => "",
            },
            IconFont::None => "",
        }
    }
}

/// The glyph set icons draw from. `none` is a real pick, not an empty icons
/// list — the per-segment toggles survive a trip through it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum IconFont {
    /// Nerd Font code points; needs a patched font.
    #[default]
    Nerd,
    /// Plain Unicode glyphs that render anywhere.
    Unicode,
    None,
}

impl IconFont {
    pub const ALL: [IconFont; 3] = [IconFont::Nerd, IconFont::Unicode, IconFont::None];

    /// How the TUI titles the font; the config uses the kebab-case variant name.
    pub fn label(self) -> &'static str {
        match self {
            IconFont::Nerd => "Nerd Fonts",
            IconFont::Unicode => "Unicode",
            IconFont::None => "None",
        }
    }

    pub fn next(self) -> IconFont {
        self.offset(1)
    }

    pub fn previous(self) -> IconFont {
        self.offset(Self::ALL.len() - 1)
    }

    fn offset(self, steps: usize) -> IconFont {
        let index = Self::ALL.iter().position(|font| *font == self).unwrap_or(0);
        Self::ALL[(index + steps) % Self::ALL.len()]
    }
}

impl Segment {
    pub fn from_name(name: &str) -> Option<Segment> {
        Segment::ALL.into_iter().find(|segment| segment.name() == name)
    }

    /// Segments named in a config list. `git` names `branch` then `changes`.
    pub fn parse_names(names: &[String]) -> Result<Vec<Segment>, String> {
        let mut segments = Vec::new();
        for name in names {
            match name.as_str() {
                "git" => segments.extend([Segment::Branch, Segment::Changes]),
                name => segments.push(Segment::from_name(name).ok_or_else(|| format!("unknown segment <{name}>"))?),
            }
        }
        Ok(segments)
    }

    pub fn deserialize_list<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Vec<Segment>, D::Error> {
        let names = Vec::<String>::deserialize(deserializer)?;
        Segment::parse_names(&names).map_err(serde::de::Error::custom)
    }
}

/// The linked-worktree mark differs from the segment's own only in Nerd Fonts —
/// in Unicode the `repo:folder` colon already says the folders are linked.
fn linked_worktree_icon(font: IconFont) -> &'static str {
    match font {
        IconFont::Nerd => "\u{f1bb}",
        _ => Segment::Worktree.icon(font),
    }
}

/// A run of text in one role. A segment renders to zero pieces when it has nothing to say.
#[derive(Debug, Clone, PartialEq)]
pub struct Piece {
    pub text: String,
    pub role: Role,
    pub url: Option<String>,
}

impl Piece {
    fn new(role: Role, text: impl Into<String>) -> Self {
        Self { text: text.into(), role, url: None }
    }
}

/// Everything segments read. Git and the issue file are loaded on first use so
/// a line without those segments never pays for them.
pub struct Sources<'a> {
    session: &'a Session,
    icons: &'a BTreeSet<Segment>,
    font: IconFont,
    repo: OnceCell<Result<Option<Repo>, String>>,
    issues: OnceCell<Result<Vec<Issue>, String>>,
}

impl<'a> Sources<'a> {
    pub fn new(session: &'a Session, icons: &'a BTreeSet<Segment>, font: IconFont) -> Self {
        Self { session, icons, font, repo: OnceCell::new(), issues: OnceCell::new() }
    }

    /// Sources that never read the disk, for a preview that looks the same wherever it runs.
    pub fn with_repo(
        session: &'a Session,
        icons: &'a BTreeSet<Segment>,
        font: IconFont,
        repo: Repo,
        issues: Vec<Issue>,
    ) -> Self {
        Self { session, icons, font, repo: OnceCell::from(Ok(Some(repo))), issues: OnceCell::from(Ok(issues)) }
    }

    fn repo(&self) -> Result<Option<&Repo>> {
        self.repo
            .get_or_init(|| {
                Repo::discover(&self.session.cwd, self.session.session_id.as_deref())
                    .map_err(|error| format!("{error:#}"))
            })
            .as_ref()
            .map(Option::as_ref)
            .map_err(|error| anyhow!("{error}"))
    }

    /// The session's issues in the followed worktree; none outside a repository.
    fn issues(&self) -> Result<&[Issue]> {
        let repo = self.repo()?;
        self.issues
            .get_or_init(|| match repo {
                Some(repo) => Issues::of(repo, self.session.session_id.as_deref())
                    .map(|issues| issues.list)
                    .map_err(|error| format!("{error:#}")),
                None => Ok(Vec::new()),
            })
            .as_deref()
            .map_err(|error| anyhow!("{error}"))
    }

    fn label(&self, segment: Segment, text: &str) -> String {
        self.labeled(segment, segment.icon(self.font), text)
    }

    /// `icon text` when `segment` has icons on; `icon` may differ from the segment's own.
    fn labeled(&self, segment: Segment, icon: &str, text: &str) -> String {
        if self.icons.contains(&segment) && !icon.is_empty() { format!("{icon} {text}") } else { text.to_string() }
    }
}

impl Segment {
    pub fn render(self, sources: &Sources) -> Result<Vec<Piece>> {
        let session = sources.session;
        Ok(match self {
            Segment::Directory => {
                vec![Piece::new(Role::Path, sources.label(self, &directory(&session.cwd, sources.repo()?)))]
            }
            Segment::Worktree => match sources.repo()? {
                Some(repo) => worktree(repo, sources, self),
                None => vec![],
            },
            Segment::Branch => match sources.repo()? {
                Some(repo) => vec![branch(repo, sources)],
                None => vec![],
            },
            Segment::Changes => match sources.repo()? {
                Some(repo) => vec![changes(repo)],
                None => vec![],
            },
            Segment::Issue => issues(sources.issues()?, sources, self),
            Segment::Focus => focus(sources)?,
            Segment::Session => session_label(session)
                .map(|label| Piece::new(Role::Muted, sources.label(self, &label)))
                .into_iter()
                .collect(),
            Segment::Model => session
                .model
                .iter()
                .map(|model| Piece::new(Role::Model, sources.labeled(self, model_icon(sources.font, model), model)))
                .collect(),
            Segment::Context => session
                .context_used_percent
                .map(|percent| {
                    let role = if percent >= 80.0 { Role::ContextHigh } else { Role::Context };
                    Piece::new(role, sources.label(self, &format!("{percent:.0}%")))
                })
                .into_iter()
                .collect(),
            Segment::Cost => {
                session.cost_usd.map(|cost| Piece::new(Role::Cost, format!("${cost:.2}"))).into_iter().collect()
            }
        })
    }
}

/// `app/src/ui` inside a repository, `~/notes` elsewhere; long paths keep their tail.
fn directory(cwd: &Path, repo: Option<&Repo>) -> String {
    let full = match repo {
        Some(repo) => match cwd.strip_prefix(&repo.root) {
            Ok(relative) if relative.as_os_str().is_empty() => repo.name.clone(),
            Ok(relative) => format!("{}/{}", repo.name, relative.display()),
            Err(_) => paths::display(cwd),
        },
        None => paths::display(cwd),
    };
    let parts: Vec<&str> = full.split('/').collect();
    if parts.len() > 3 { format!("…/{}", parts[parts.len() - 3..].join("/")) } else { full }
}

/// `segment` owns the icon toggle and may differ from the drawn glyph: Focus
/// borrows these pieces with the worktree's own mark.
fn worktree(repo: &Repo, sources: &Sources, segment: Segment) -> Vec<Piece> {
    match &repo.worktree {
        Some(worktree) => vec![
            Piece::new(Role::Worktree, sources.labeled(segment, linked_worktree_icon(sources.font), &repo.name)),
            Piece::new(Role::Muted, ":"),
            Piece::new(Role::Worktree, worktree.as_str()),
        ],
        None => vec![Piece::new(Role::Worktree, sources.label(segment, &repo.name))],
    }
}

fn branch(repo: &Repo, sources: &Sources) -> Piece {
    let head = match &repo.head {
        Head::Branch(name) => name.clone(),
        Head::Detached(oid) => format!("@{oid}"),
    };
    Piece::new(Role::Branch, sources.label(Segment::Branch, &head))
}

fn changes(repo: &Repo) -> Piece {
    match repo.changed_files {
        0 => Piece::new(Role::Clean, "✓"),
        count => Piece::new(Role::Dirty, format!("±{count}")),
    }
}

/// The issue the session set wins; else the worktree it works in, when linked.
/// In the main checkout there is nothing to say — the work is just "here".
fn focus(sources: &Sources) -> Result<Vec<Piece>> {
    match sources.issues()? {
        [] => Ok(match sources.repo()? {
            Some(repo) if repo.worktree.is_some() => worktree(repo, sources, Segment::Focus),
            _ => vec![],
        }),
        list => Ok(issues(list, sources, Segment::Focus)),
    }
}

/// The first issue in full, the rest by id. `segment` owns the icon toggle,
/// like `worktree` — Focus draws these with the issue's own mark.
fn issues(issues: &[Issue], sources: &Sources, segment: Segment) -> Vec<Piece> {
    let Some((first, rest)) = issues.split_first() else {
        return vec![];
    };
    let text = match &first.title {
        Some(title) => format!("{} {}", first.id, first_words(title, TITLE_WORDS)),
        None => first.id.clone(),
    };
    let mut pieces = vec![Piece {
        url: first.url.clone(),
        ..Piece::new(Role::Issue, sources.labeled(segment, Segment::Issue.icon(sources.font), &text))
    }];
    if let Some(state) = &first.state {
        pieces.push(Piece::new(Role::Muted, format!(" ({state})")));
    }
    for issue in rest {
        pieces.push(Piece { url: issue.url.clone(), ..Piece::new(Role::Issue, format!(" {}", issue.id)) });
    }
    pieces
}

/// The session's name when the agent sends one; otherwise the id's short form.
/// Session ids are UUIDs, so eight characters identify the session.
fn session_label(session: &Session) -> Option<String> {
    if let Some(name) = &session.session_name {
        return Some(first_words(name, TITLE_WORDS));
    }
    session.session_id.as_deref().map(|id| id.get(..8).unwrap_or(id).to_string())
}

/// Model-name needles → their glyphs, checked in order so a compound name like
/// `gpt-5.1-codex` takes the book rather than the OpenAI knot. Anything that
/// matches none keeps the segment's own icon.
const MODEL_ICONS: &[(&str, &str)] = &[
    ("opus", "\u{f4f5}"),      // north star
    ("sonnet", "\u{f219}"),    // diamond
    ("haiku", "\u{f06c}"),     // leaf
    ("fable", "\u{f06d3}"),    // quill
    ("mythos", "\u{ef0d}"),    // scroll
    ("claude", "\u{f069}"),    // Anthropic's starburst
    ("codex", "\u{f00bd}"),    // bound book
    ("gpt", "\u{ec81}"),       // OpenAI knot
    ("gemini", "\u{f0ae2}"),   // four-point sparkle
    ("grok", "\u{f0b05}"),     // xAI's X
    ("deepseek", "\u{f18b4}"), // whale
    ("codestral", "\u{ef16}"), // wind
    ("mistral", "\u{ef16}"),   // wind
    ("kimi", "\u{f186}"),      // moon
    ("moonshot", "\u{f186}"),
    ("copilot", "\u{ec1e}"), // copilot
    ("swe", "\u{f121}"),     // code brackets, the software engineer
    ("devin", "\u{f121}"),
    ("glm", "\u{f075}"),     // chat bubble, ChatGLM's mark
    ("llama", "\u{edfe}"),   // Meta's loop
    ("phi", "\u{f0372}"),    // Microsoft's panes
    ("qwen", "\u{f1331}"),   // a CJK ideogram
    ("cohere", "\u{f0564}"), // two shapes joined
    ("minimax", "\u{ed63}"), // chess knight — the game-tree algorithm
];

/// Model families each get a mark in Nerd Fonts; outside it the segment's own
/// glyph stands in — plain Unicode has no room for a distinct mark per family.
fn model_icon(font: IconFont, model: &str) -> &'static str {
    if font != IconFont::Nerd {
        return Segment::Model.icon(font);
    }
    let name = model.to_lowercase();
    MODEL_ICONS
        .iter()
        .find(|(needle, _)| name.contains(needle))
        .map(|(_, icon)| *icon)
        .unwrap_or_else(|| Segment::Model.icon(font))
}

fn first_words(text: &str, count: usize) -> String {
    let words: Vec<&str> = text.split_whitespace().collect();
    if words.len() <= count { words.join(" ") } else { format!("{}…", words[..count].join(" ")) }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    fn repo(worktree: Option<&str>) -> Repo {
        Repo {
            root: PathBuf::from("/work/app"),
            git_dir: PathBuf::from("/work/app/.git"),
            name: "app".into(),
            worktree: worktree.map(str::to_string),
            declared: None,
            head: Head::Branch("main".into()),
            changed_files: 0,
        }
    }

    #[test]
    fn directories_are_repository_relative_and_keep_their_tail() {
        let repo = repo(None);
        assert_eq!(directory(Path::new("/work/app"), Some(&repo)), "app");
        assert_eq!(directory(Path::new("/work/app/src"), Some(&repo)), "app/src");
        assert_eq!(directory(Path::new("/work/app/src/ui/button"), Some(&repo)), "…/src/ui/button");
    }

    #[test]
    fn linked_worktrees_show_their_folder_after_the_repository() {
        let session = Session {
            cwd: PathBuf::from("/work/app"),
            model: None,
            context_used_percent: None,
            cost_usd: None,
            session_id: None,
            session_name: None,
        };
        let no_icons = BTreeSet::new();
        let sources = Sources::new(&session, &no_icons, IconFont::Nerd);
        let text: String = worktree(&repo(Some("app-auth")), &sources, Segment::Worktree)
            .into_iter()
            .map(|piece| piece.text)
            .collect();
        assert_eq!(text, "app:app-auth");
        let text: String =
            worktree(&repo(None), &sources, Segment::Worktree).into_iter().map(|piece| piece.text).collect();
        assert_eq!(text, "app");
    }

    /// Focus picks the most specific statement of the work: the declared issue,
    /// else the linked worktree, else nothing at all.
    #[test]
    fn focus_prefers_the_issue_then_the_worktree_then_nothing() {
        let session = Session {
            cwd: PathBuf::from("/work/app"),
            model: None,
            context_used_percent: None,
            cost_usd: None,
            session_id: None,
            session_name: None,
        };
        let no_icons = BTreeSet::new();
        let focus = |repo: Repo, issues: Vec<Issue>| {
            Segment::Focus
                .render(&Sources::with_repo(&session, &no_icons, IconFont::Nerd, repo, issues))
                .unwrap()
                .into_iter()
                .map(|piece| piece.text)
                .collect::<String>()
        };
        let issue = Issue { id: "ENG-1".into(), title: Some("Fix auth".into()), state: None, url: None };
        assert_eq!(focus(repo(Some("app-auth")), vec![issue]), "ENG-1 Fix auth");
        assert_eq!(focus(repo(Some("app-auth")), vec![]), "app:app-auth");
        assert_eq!(focus(repo(None), vec![]), "");
    }

    #[test]
    fn the_session_segment_prefers_the_name_then_the_short_id() {
        let session = |id: Option<&str>, name: Option<&str>| Session {
            cwd: PathBuf::from("/work/app"),
            model: None,
            context_used_percent: None,
            cost_usd: None,
            session_id: id.map(str::to_string),
            session_name: name.map(str::to_string),
        };
        let named = session(Some("82570de0-186d-4628-9996-a5b2a03955ea"), Some("Tidy up"));
        assert_eq!(session_label(&named).as_deref(), Some("Tidy up"));
        let unnamed = session(Some("82570de0-186d-4628-9996-a5b2a03955ea"), None);
        assert_eq!(session_label(&unnamed).as_deref(), Some("82570de0"));
        let titled = session(None, Some("Claude sessions messaging each other"));
        assert_eq!(session_label(&titled).as_deref(), Some("Claude sessions messaging each…"));
        assert_eq!(session_label(&session(None, None)), None);
    }

    #[test]
    fn model_icons_match_families_and_compound_names_take_the_specific_one() {
        assert_eq!(model_icon(IconFont::Nerd, "Sonnet 5.5"), "\u{f219}");
        assert_eq!(model_icon(IconFont::Nerd, "gpt-5.1-codex"), "\u{f00bd}");
        assert_eq!(model_icon(IconFont::Nerd, "[Devin] SWE 2"), "\u{f121}");
        assert_eq!(model_icon(IconFont::Nerd, "qwen3-coder"), "\u{f1331}");
        assert_eq!(model_icon(IconFont::Nerd, "MiniMax-M2"), "\u{ed63}");
        assert_eq!(model_icon(IconFont::Nerd, "some-future-model"), Segment::Model.icon(IconFont::Nerd));
    }

    /// Unicode icons must render without a patched font: anything in a Private
    /// Use Area is a Nerd Font glyph and shows as tofu where Unicode was picked.
    #[test]
    fn unicode_icons_stay_out_of_the_private_use_area() {
        let private_use = |character: char| {
            ('\u{e000}'..='\u{f8ff}').contains(&character)
                || ('\u{f0000}'..='\u{ffffd}').contains(&character)
                || ('\u{100000}'..='\u{10fffd}').contains(&character)
        };
        for segment in Segment::ALL {
            assert!(!segment.icon(IconFont::Unicode).chars().any(private_use), "{segment:?}");
            assert_eq!(segment.icon(IconFont::None), "");
        }
        assert!(!model_icon(IconFont::Unicode, "Opus").chars().any(private_use));
        assert!(!linked_worktree_icon(IconFont::Unicode).chars().any(private_use));
    }

    #[test]
    fn issue_titles_keep_their_first_four_words() {
        assert_eq!(first_words("Fix the auth flow", 4), "Fix the auth flow");
        assert_eq!(first_words("Point Manage payment at Suby's customer portal", 4), "Point Manage payment at…");
    }
}
