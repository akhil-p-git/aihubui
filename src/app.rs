//! Application state. Keys and server replies go in; the side effects the event loop must run come
//! out as `Cmd`s, so every mode and the guards around sending can be tested without a terminal or a server.
//!
//! The screen is one conversation with the message box always active. Everything else is a slash
//! command typed into that box (`/model`, `/resume`, ...), as in Claude Code.

use std::collections::HashSet;

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::widgets::ListState;

use crate::api::{Chat, ChatDetail, Event, Message, ModelInfo, Models, SendRequest};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Conn {
    Connecting,
    Ready,
    Failed(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Confirm {
    DeleteChat { id: String, title: String },
    PaidSend { model: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Overlay {
    None,
    Models {
        cursor: usize,
    },
    Confirm(Confirm),
    /// The chat picker. Typing edits `App::search`; the selection lives in `App::list`.
    Resume,
    Help,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    Model,
    Effort,
    New,
    Resume,
    Delete,
    Retry,
    Help,
    Quit,
}

pub struct CommandSpec {
    pub command: Command,
    pub name: &'static str,
    pub aliases: &'static [&'static str],
    pub usage: &'static str,
    pub about: &'static str,
}

pub const COMMANDS: &[CommandSpec] = &[
    CommandSpec {
        command: Command::Model,
        name: "model",
        aliases: &[],
        usage: "/model [name]",
        about: "Pick the model, or switch to one by name",
    },
    CommandSpec {
        command: Command::Effort,
        name: "effort",
        aliases: &["intensity"],
        usage: "/effort [level]",
        about: "Set the intensity; no level cycles",
    },
    CommandSpec {
        command: Command::New,
        name: "new",
        aliases: &["clear"],
        usage: "/new",
        about: "Start a new chat",
    },
    CommandSpec {
        command: Command::Resume,
        name: "resume",
        aliases: &[],
        usage: "/resume [search]",
        about: "Open an earlier chat",
    },
    CommandSpec {
        command: Command::Delete,
        name: "delete",
        aliases: &[],
        usage: "/delete",
        about: "Delete the open chat (asks first)",
    },
    CommandSpec {
        command: Command::Retry,
        name: "retry",
        aliases: &[],
        usage: "/retry",
        about: "Reconnect to aihub-web",
    },
    CommandSpec {
        command: Command::Help,
        name: "help",
        aliases: &[],
        usage: "/help",
        about: "Show the commands and keys",
    },
    CommandSpec {
        command: Command::Quit,
        name: "quit",
        aliases: &["exit"],
        usage: "/quit",
        about: "Quit aihubui",
    },
];

fn find_command(name: &str) -> Option<&'static CommandSpec> {
    let name = name.to_lowercase();
    COMMANDS
        .iter()
        .find(|c| c.name == name || c.aliases.contains(&name.as_str()))
}

/// What Enter does with the text in the box.
enum Submission {
    Message,
    Run(Command, String),
    Unknown(String),
}

/// The draft that sends `text` as a message again: a leading `/` is doubled so the box does not
/// read it as a command.
fn draft_for(text: String) -> String {
    if text.starts_with('/') {
        format!("/{text}")
    } else {
        text
    }
}

/// A side effect for the event loop to run.
#[derive(Debug, Clone, PartialEq)]
pub enum Cmd {
    LoadModels,
    LoadChats(String),
    LoadChat(String),
    Send(SendRequest),
    /// Cut the reply connection. The id, when there is one, is the chat to reload afterwards so the
    /// partial reply the server stored is shown.
    Stop(Option<String>),
    Delete(String),
    Quit,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Streaming {
    pub text: String,
    pub think_chars: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    pub text: String,
    pub is_error: bool,
}

/// A chat load in flight. `reset_model` is true when the user opened the chat (adopt its model and
/// effort) and false when reloading after a stop or a dropped stream (keep what is selected).
struct Opening {
    id: String,
    reset_model: bool,
}

pub struct App {
    pub base: String,
    pub conn: Conn,
    pub chats: Vec<Chat>,
    pub list: ListState,
    pub current: Option<Chat>,
    pub messages: Vec<Message>,
    /// Text models only, available ones first, then by tier (local, free, paid) and name.
    pub models: Vec<ModelInfo>,
    pub default_model: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub input: String,
    pub overlay: Overlay,
    pub stream: Option<Streaming>,
    /// The text just sent, shown until the server confirms it, and restored to the input if the send fails.
    pub pending_user: Option<String>,
    /// Lines scrolled up from the newest message; 0 follows the end.
    pub scroll_back: usize,
    pub status: Option<Status>,
    /// The chat picker's search text. Empty whenever the picker is closed.
    pub search: String,
    /// The highlighted row of the slash-command menu.
    pub menu_cursor: usize,
    pub tick: u64,
    /// Wall-clock milliseconds since the epoch, set by the event loop before each draw.
    pub now_ms: i64,
    paid_ok: HashSet<String>,
    opening: Option<Opening>,
    select_after_load: Option<String>,
    /// The exact input for which Esc closed the command menu, so Enter sends it as a message.
    menu_off_for: Option<String>,
}

fn tier_rank(tier: &str) -> u8 {
    match tier {
        "local" => 0,
        "free" => 1,
        _ => 2,
    }
}

impl App {
    pub fn new(base: String) -> Self {
        App {
            base,
            conn: Conn::Connecting,
            chats: Vec::new(),
            list: ListState::default(),
            current: None,
            messages: Vec::new(),
            models: Vec::new(),
            default_model: None,
            model: None,
            effort: None,
            input: String::new(),
            overlay: Overlay::None,
            stream: None,
            pending_user: None,
            scroll_back: 0,
            status: None,
            search: String::new(),
            menu_cursor: 0,
            tick: 0,
            now_ms: 0,
            paid_ok: HashSet::new(),
            opening: None,
            select_after_load: None,
            menu_off_for: None,
        }
    }

    pub fn start_cmds(&mut self) -> Vec<Cmd> {
        self.conn = Conn::Connecting;
        vec![Cmd::LoadModels, Cmd::LoadChats(self.search.clone())]
    }

    fn info(&self, id: &str) -> Option<&ModelInfo> {
        self.models.iter().find(|m| m.id == id)
    }

    pub fn current_model(&self) -> Option<&ModelInfo> {
        self.model.as_deref().and_then(|id| self.info(id))
    }

    pub fn selected_chat(&self) -> Option<&Chat> {
        self.list.selected().and_then(|i| self.chats.get(i))
    }

    /// The effort that will be used: the one picked, else the model's default.
    pub fn effective_effort(&self) -> Option<String> {
        let efforts = self.current_model()?.efforts.as_ref()?;
        self.effort
            .clone()
            .filter(|e| efforts.levels.contains(e))
            .or_else(|| efforts.default.clone())
    }

    /// The commands the menu offers for what is typed so far. The menu is open while the box holds
    /// a single word that starts with `/` (not `//`), nothing else is on screen, and Esc has not
    /// closed it for this exact text.
    pub fn menu_matches(&self) -> Vec<&'static CommandSpec> {
        let Some(prefix) = self.input.strip_prefix('/') else {
            return Vec::new();
        };
        if self.overlay != Overlay::None
            || prefix.starts_with('/')
            || prefix.contains(char::is_whitespace)
            || self.menu_off_for.as_deref() == Some(self.input.as_str())
        {
            return Vec::new();
        }
        let prefix = prefix.to_lowercase();
        COMMANDS
            .iter()
            .filter(|c| {
                c.name.starts_with(&prefix) || c.aliases.iter().any(|a| a.starts_with(&prefix))
            })
            .collect()
    }

    fn set_status(&mut self, text: impl Into<String>) {
        self.status = Some(Status {
            text: text.into(),
            is_error: false,
        });
    }

    fn set_error(&mut self, text: impl Into<String>) {
        self.status = Some(Status {
            text: text.into(),
            is_error: true,
        });
    }

    // ---- server replies ----

    pub fn apply_models(&mut self, result: Result<Models, String>) {
        match result {
            Ok(payload) => {
                let mut models: Vec<ModelInfo> =
                    payload.models.into_iter().filter(|m| m.is_text()).collect();
                models.sort_by_key(|m| (!m.available, tier_rank(&m.tier), m.name.to_lowercase()));
                self.models = models;
                self.default_model = payload.default_model;
                if self.model.as_ref().is_none_or(|m| self.info(m).is_none()) {
                    self.model = self
                        .default_model
                        .clone()
                        .filter(|m| self.info(m).is_some());
                }
                self.conn = Conn::Ready;
            }
            Err(e) if self.models.is_empty() => self.conn = Conn::Failed(e),
            Err(e) => {
                // A /retry that fails after models were loaded once: keep working with those.
                self.conn = Conn::Ready;
                self.set_error(e);
            }
        }
    }

    /// `query` is the search the reply answers; a reply for an older search is dropped.
    pub fn apply_chats(&mut self, query: &str, result: Result<Vec<Chat>, String>) {
        if query != self.search {
            return;
        }
        match result {
            Ok(chats) => {
                let keep = self
                    .select_after_load
                    .take()
                    .or_else(|| self.selected_chat().map(|c| c.id.clone()));
                self.chats = chats;
                let index = keep
                    .and_then(|id| self.chats.iter().position(|c| c.id == id))
                    .or(if self.chats.is_empty() { None } else { Some(0) });
                self.list.select(index);
            }
            Err(e) => self.set_error(e),
        }
    }

    pub fn apply_chat(&mut self, id: &str, result: Result<ChatDetail, String>) {
        let Some(opening) = self.opening.as_ref().filter(|o| o.id == id) else {
            return; // the user has moved on; this reply is stale
        };
        let reset_model = opening.reset_model;
        self.opening = None;
        match result {
            Ok(detail) => {
                if reset_model {
                    let usable = self.info(&detail.chat.model).is_some_and(|m| m.available);
                    self.model = if usable {
                        Some(detail.chat.model.clone())
                    } else {
                        self.default_model.clone()
                    };
                    self.effort = detail.chat.effort.clone();
                }
                self.messages = detail.messages;
                self.current = Some(detail.chat);
                self.scroll_back = 0;
            }
            Err(e) => self.set_error(e),
        }
    }

    pub fn apply_event(&mut self, event: Event) -> Vec<Cmd> {
        if self.stream.is_none() {
            return vec![]; // a late event from a reply that was stopped
        }
        match event {
            Event::Chat { chat, user } => {
                let is_new = self.current.as_ref().is_none_or(|c| c.id != chat.id);
                if is_new {
                    self.select_after_load = Some(chat.id.clone());
                }
                self.current = Some(chat);
                if let Some(user) = user {
                    self.messages.push(user);
                }
                self.pending_user = None;
                self.scroll_back = 0;
                if is_new {
                    vec![Cmd::LoadChats(self.search.clone())]
                } else {
                    vec![]
                }
            }
            Event::Note { dropped } => {
                self.set_status(format!(
                    "{dropped} earlier message(s) were left out to fit the model's context"
                ));
                vec![]
            }
            Event::Think(d) => {
                if let Some(s) = self.stream.as_mut() {
                    s.think_chars += d.chars().count();
                }
                vec![]
            }
            Event::Text(d) => {
                if let Some(s) = self.stream.as_mut() {
                    s.text.push_str(&d);
                }
                vec![]
            }
            Event::Done(message) => {
                self.messages.push(message);
                self.stream = None;
                vec![Cmd::LoadChats(self.search.clone())]
            }
            Event::Error(message) => {
                if let Some(e) = &message.error {
                    self.set_error(e.message.clone());
                }
                self.messages.push(message);
                self.stream = None;
                vec![Cmd::LoadChats(self.search.clone())]
            }
            Event::Progress | Event::Unknown(_) => vec![],
        }
    }

    pub fn stream_ended(&mut self, result: Result<(), String>) -> Vec<Cmd> {
        let Err(e) = result else {
            self.stream = None;
            return vec![];
        };
        if self.stream.is_none() {
            return vec![]; // already stopped by the user
        }
        self.stream = None;
        self.set_error(e);
        if let Some(text) = self.pending_user.take() {
            self.input = draft_for(text); // the server never saw it: give it back
        }
        match &self.current {
            Some(chat) => {
                let id = chat.id.clone();
                self.opening = Some(Opening {
                    id: id.clone(),
                    reset_model: false,
                });
                vec![Cmd::LoadChat(id)]
            }
            None => vec![],
        }
    }

    pub fn deleted(&mut self, id: &str, result: Result<(), String>) -> Vec<Cmd> {
        match result {
            Ok(()) => {
                if self.current.as_ref().is_some_and(|c| c.id == id) {
                    self.reset_conversation();
                }
                self.set_status("chat deleted");
                vec![Cmd::LoadChats(self.search.clone())]
            }
            Err(e) => {
                self.set_error(e);
                vec![]
            }
        }
    }

    fn reset_conversation(&mut self) {
        self.current = None;
        self.messages.clear();
        self.effort = None;
        self.model = self
            .default_model
            .clone()
            .filter(|m| self.info(m).is_some());
        self.scroll_back = 0;
        self.opening = None;
    }

    // ---- keys ----

    /// Pasted text goes into the message box (newlines kept, never sent by itself) or the picker's search.
    pub fn on_paste(&mut self, text: &str) -> Vec<Cmd> {
        match self.overlay {
            Overlay::None if !matches!(self.conn, Conn::Failed(_)) => {
                let before = self.input.clone();
                self.input.push_str(&text.replace('\r', "\n"));
                self.after_edit(&before);
                vec![]
            }
            Overlay::Resume => {
                self.search.push_str(&text.replace(['\r', '\n'], " "));
                vec![Cmd::LoadChats(self.search.clone())]
            }
            _ => vec![],
        }
    }

    pub fn on_key(&mut self, key: KeyEvent) -> Vec<Cmd> {
        if key.kind != KeyEventKind::Press {
            return vec![];
        }
        self.status = None;
        if key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL) {
            return if self.stream.is_some() {
                self.stop()
            } else {
                vec![Cmd::Quit]
            };
        }
        if matches!(self.conn, Conn::Failed(_)) {
            return match key.code {
                KeyCode::Char('r') => self.start_cmds(),
                KeyCode::Char('q') | KeyCode::Esc => vec![Cmd::Quit],
                _ => vec![],
            };
        }
        match self.overlay.clone() {
            Overlay::Models { cursor } => self.models_key(key, cursor),
            Overlay::Confirm(confirm) => self.confirm_key(key, confirm),
            Overlay::Resume => self.resume_key(key),
            Overlay::Help => self.help_key(key),
            Overlay::None => self.compose_key(key),
        }
    }

    fn stop(&mut self) -> Vec<Cmd> {
        self.stream = None;
        if let Some(text) = self.pending_user.take() {
            self.input = draft_for(text);
        }
        match &self.current {
            Some(chat) => {
                let id = chat.id.clone();
                self.opening = Some(Opening {
                    id: id.clone(),
                    reset_model: false,
                });
                vec![Cmd::Stop(Some(id))]
            }
            None => vec![Cmd::Stop(None)],
        }
    }

    fn scroll_key(&mut self, code: KeyCode) -> bool {
        match code {
            KeyCode::PageUp => self.scroll_back = self.scroll_back.saturating_add(10),
            KeyCode::PageDown => self.scroll_back = self.scroll_back.saturating_sub(10),
            _ => return false,
        }
        true
    }

    fn move_selection(&mut self, delta: isize) {
        if self.chats.is_empty() {
            return;
        }
        let last = self.chats.len() as isize - 1;
        let current = self.list.selected().unwrap_or(0) as isize;
        self.list
            .select(Some((current + delta).clamp(0, last) as usize));
    }

    fn open_selected(&mut self) -> Vec<Cmd> {
        let Some(chat) = self.selected_chat() else {
            return vec![];
        };
        if self.stream.is_some() {
            self.set_error(
                "a reply is still coming in: press Esc in the message box to stop it first",
            );
            return vec![];
        }
        let id = chat.id.clone();
        self.opening = Some(Opening {
            id: id.clone(),
            reset_model: true,
        });
        vec![Cmd::LoadChat(id)]
    }

    fn compose_key(&mut self, key: KeyEvent) -> Vec<Cmd> {
        if self.scroll_key(key.code) {
            return vec![];
        }
        let before = self.input.clone();
        let cmds = self.compose_edit(key);
        self.after_edit(&before);
        cmds
    }

    /// Bookkeeping after the box changed: the menu starts from its first row, and an Esc that
    /// closed the menu no longer applies once the text is different.
    fn after_edit(&mut self, before: &str) {
        if self.input == before {
            return;
        }
        self.menu_cursor = 0;
        if self.menu_off_for.as_deref() != Some(self.input.as_str()) {
            self.menu_off_for = None;
        }
    }

    fn compose_edit(&mut self, key: KeyEvent) -> Vec<Cmd> {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let newline = key
            .modifiers
            .intersects(KeyModifiers::ALT | KeyModifiers::SHIFT);
        let menu = self.menu_matches();
        let last_row = menu.len().saturating_sub(1);
        match key.code {
            KeyCode::Esc => {
                if self.stream.is_some() {
                    return self.stop();
                }
                if !menu.is_empty() {
                    self.menu_off_for = Some(self.input.clone());
                }
                vec![]
            }
            KeyCode::Tab => {
                if let Some(spec) = menu.get(self.menu_cursor.min(last_row)) {
                    self.input = format!("/{} ", spec.name);
                }
                vec![]
            }
            KeyCode::Up if !menu.is_empty() => {
                self.menu_cursor = self.menu_cursor.min(last_row).saturating_sub(1);
                vec![]
            }
            KeyCode::Down if !menu.is_empty() => {
                self.menu_cursor = (self.menu_cursor + 1).min(last_row);
                vec![]
            }
            KeyCode::Enter if newline => {
                self.input.push('\n');
                vec![]
            }
            KeyCode::Enter => self.submit(),
            KeyCode::Char('j') if ctrl => {
                self.input.push('\n');
                vec![]
            }
            KeyCode::Char('o') if ctrl => {
                self.open_models();
                vec![]
            }
            KeyCode::Char('e') if ctrl => {
                self.cycle_effort();
                vec![]
            }
            KeyCode::Char('u') if ctrl => {
                self.input.clear();
                vec![]
            }
            KeyCode::Char('w') if ctrl => {
                let trimmed = self.input.trim_end().len();
                let cut = self.input[..trimmed]
                    .rfind(char::is_whitespace)
                    .map_or(0, |i| i + 1);
                self.input.truncate(cut);
                vec![]
            }
            KeyCode::Backspace => {
                self.input.pop();
                vec![]
            }
            KeyCode::Char(c) if !ctrl && !key.modifiers.contains(KeyModifiers::ALT) => {
                self.input.push(c);
                vec![]
            }
            _ => vec![],
        }
    }

    // ---- slash commands ----

    fn submission(&self) -> Submission {
        let text = self.input.trim();
        let Some(rest) = text.strip_prefix('/') else {
            return Submission::Message;
        };
        if text.contains('\n') || self.menu_off_for.as_deref() == Some(self.input.as_str()) {
            return Submission::Message;
        }
        let (name, args) = match rest.split_once(char::is_whitespace) {
            Some((name, args)) => (name, args.trim()),
            None => (rest, ""),
        };
        // A path such as /etc/hosts, or the // escape, is text, not a command name.
        if name.is_empty() || name.contains('/') {
            return Submission::Message;
        }
        match find_command(name) {
            Some(spec) => Submission::Run(spec.command, args.to_string()),
            None => Submission::Unknown(name.to_string()),
        }
    }

    fn submit(&mut self) -> Vec<Cmd> {
        let menu = self.menu_matches();
        if let Some(spec) = menu.get(self.menu_cursor.min(menu.len().saturating_sub(1))) {
            return self.run_command(spec.command, "");
        }
        match self.submission() {
            Submission::Message => self.try_send(),
            Submission::Run(command, args) => self.run_command(command, &args),
            Submission::Unknown(name) => {
                self.set_error(format!(
                    "unknown command /{name}: /help lists them (start with // to send a leading slash)"
                ));
                vec![]
            }
        }
    }

    /// Runs a command. The box is cleared when it worked and left alone when it did not, so the
    /// text can be corrected.
    fn run_command(&mut self, command: Command, args: &str) -> Vec<Cmd> {
        if self.stream.is_some() && !matches!(command, Command::Help | Command::Quit) {
            self.set_error("a reply is still coming in: press Esc to stop it first");
            return vec![];
        }
        let result: Result<Vec<Cmd>, String> = match command {
            Command::Model if args.is_empty() => {
                self.open_models();
                Ok(vec![])
            }
            Command::Model => self.pick_model_named(args).map(|()| vec![]),
            Command::Effort if args.is_empty() => {
                self.cycle_effort();
                Ok(vec![])
            }
            Command::Effort => self.set_effort(args).map(|()| vec![]),
            Command::New => {
                self.reset_conversation();
                Ok(vec![])
            }
            Command::Resume => {
                self.overlay = Overlay::Resume;
                self.search = args.to_string();
                Ok(vec![Cmd::LoadChats(self.search.clone())])
            }
            Command::Delete => match &self.current {
                Some(chat) => {
                    self.overlay = Overlay::Confirm(Confirm::DeleteChat {
                        id: chat.id.clone(),
                        title: chat.title.clone(),
                    });
                    Ok(vec![])
                }
                None => Err("no chat is open: /resume opens one".to_string()),
            },
            Command::Retry => Ok(self.start_cmds()),
            Command::Help => {
                self.overlay = Overlay::Help;
                Ok(vec![])
            }
            Command::Quit => Ok(vec![Cmd::Quit]),
        };
        match result {
            Ok(cmds) => {
                self.input.clear();
                cmds
            }
            Err(e) => {
                self.set_error(e);
                vec![]
            }
        }
    }

    // ---- sending ----

    /// The text Enter would send: trimmed, with one leading `/` removed from a `//` escape.
    fn message_text(&self) -> String {
        let text = self.input.trim();
        match text.strip_prefix('/') {
            Some(rest) if rest.starts_with('/') => rest.to_string(),
            _ => text.to_string(),
        }
    }

    fn try_send(&mut self) -> Vec<Cmd> {
        let text = self.message_text();
        if text.is_empty() {
            return vec![];
        }
        if self.stream.is_some() {
            self.set_error("a reply is still coming in: Esc stops it");
            return vec![];
        }
        if self.opening.as_ref().is_some_and(|o| o.reset_model) {
            self.set_error("still loading this chat");
            return vec![];
        }
        let Some(model) = self.model.clone() else {
            self.set_error("no model is available: /model shows why");
            return vec![];
        };
        let Some(info) = self.info(&model) else {
            self.set_error("that model is no longer listed: /model picks another");
            return vec![];
        };
        if !info.available {
            let reason = info
                .reason
                .clone()
                .unwrap_or_else(|| "it is not available".to_string());
            self.set_error(format!("{} can't be used: {reason}", info.name));
            return vec![];
        }
        if info.costs_or_leaves() && !self.paid_ok.contains(&model) {
            self.overlay = Overlay::Confirm(Confirm::PaidSend { model });
            return vec![];
        }
        let request = SendRequest {
            chat_id: self.current.as_ref().map(|c| c.id.clone()),
            text: text.clone(),
            model,
            effort: self.effective_effort(),
        };
        self.input.clear();
        self.pending_user = Some(text);
        self.stream = Some(Streaming::default());
        self.scroll_back = 0;
        vec![Cmd::Send(request)]
    }

    fn open_models(&mut self) {
        let cursor = self
            .model
            .as_deref()
            .and_then(|id| self.models.iter().position(|m| m.id == id))
            .unwrap_or(0);
        self.overlay = Overlay::Models { cursor };
    }

    /// Selects the model at `index` of `self.models`, or says why it can't be used.
    fn pick_model(&mut self, index: usize) -> Result<(), String> {
        let Some(m) = self.models.get(index) else {
            return Err("no such model".to_string());
        };
        if !m.available {
            let reason = m
                .reason
                .clone()
                .unwrap_or_else(|| "it is not available".to_string());
            return Err(format!("{} can't be used: {reason}", m.name));
        }
        let (id, name) = (m.id.clone(), m.name.clone());
        if self.model.as_deref() != Some(id.as_str()) {
            self.effort = None;
        }
        self.model = Some(id);
        self.set_status(format!("model: {name}"));
        Ok(())
    }

    /// `/model <name>`: an exact id or name wins, otherwise a single partial match.
    fn pick_model_named(&mut self, wanted: &str) -> Result<(), String> {
        let wanted = wanted.trim().to_lowercase();
        let matching = |exact: bool| -> Vec<usize> {
            self.models
                .iter()
                .enumerate()
                .filter(|(_, m)| {
                    let (id, name) = (m.id.to_lowercase(), m.name.to_lowercase());
                    if exact {
                        id == wanted || name == wanted
                    } else {
                        id.contains(&wanted) || name.contains(&wanted)
                    }
                })
                .map(|(i, _)| i)
                .collect()
        };
        let mut hits = matching(true);
        if hits.is_empty() {
            hits = matching(false);
        }
        match hits.as_slice() {
            [] => Err(format!("no model matches \"{wanted}\": /model lists them")),
            [index] => self.pick_model(*index),
            many => {
                let names: Vec<&str> = many
                    .iter()
                    .take(4)
                    .map(|&i| self.models[i].id.as_str())
                    .collect();
                Err(format!(
                    "\"{wanted}\" matches {} models ({}{}): be more specific",
                    many.len(),
                    names.join(", "),
                    if many.len() > 4 { ", ..." } else { "" }
                ))
            }
        }
    }

    fn cycle_effort(&mut self) {
        let Some(efforts) = self.current_model().and_then(|m| m.efforts.clone()) else {
            self.set_status("this model has no intensity setting");
            return;
        };
        if efforts.levels.is_empty() {
            return;
        }
        let current = self.effective_effort();
        let at = current.and_then(|c| efforts.levels.iter().position(|l| *l == c));
        let next = efforts.levels[at.map_or(0, |i| (i + 1) % efforts.levels.len())].clone();
        self.set_status(format!("intensity: {next}"));
        self.effort = Some(next);
    }

    fn set_effort(&mut self, wanted: &str) -> Result<(), String> {
        let Some(model) = self.current_model() else {
            return Err("no model is selected".to_string());
        };
        let Some(efforts) = model.efforts.clone() else {
            return Err(format!("{} has no intensity setting", model.name));
        };
        let name = model.name.clone();
        let wanted = wanted.trim().to_lowercase();
        match efforts.levels.iter().find(|l| l.to_lowercase() == wanted) {
            Some(level) => {
                self.set_status(format!("intensity: {level}"));
                self.effort = Some(level.clone());
                Ok(())
            }
            None => Err(format!(
                "intensity for {name} is one of: {}",
                efforts.levels.join(", ")
            )),
        }
    }

    // ---- overlays ----

    fn models_key(&mut self, key: KeyEvent, cursor: usize) -> Vec<Cmd> {
        let last = self.models.len().saturating_sub(1);
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => self.overlay = Overlay::None,
            KeyCode::Char('j') | KeyCode::Down => {
                self.overlay = Overlay::Models {
                    cursor: (cursor + 1).min(last),
                }
            }
            KeyCode::Char('k') | KeyCode::Up => {
                self.overlay = Overlay::Models {
                    cursor: cursor.saturating_sub(1),
                }
            }
            KeyCode::Enter => match self.pick_model(cursor) {
                Ok(()) => self.overlay = Overlay::None,
                Err(e) => self.set_error(e),
            },
            _ => {}
        }
        vec![]
    }

    fn confirm_key(&mut self, key: KeyEvent, confirm: Confirm) -> Vec<Cmd> {
        match key.code {
            KeyCode::Char('y') | KeyCode::Char('Y') => {
                self.overlay = Overlay::None;
                match confirm {
                    Confirm::DeleteChat { id, .. } => vec![Cmd::Delete(id)],
                    Confirm::PaidSend { model } => {
                        self.paid_ok.insert(model);
                        self.try_send()
                    }
                }
            }
            KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => {
                self.overlay = Overlay::None;
                vec![]
            }
            _ => vec![],
        }
    }

    /// The chat picker: letters edit the search (which the server applies), arrows move, Enter opens.
    fn resume_key(&mut self, key: KeyEvent) -> Vec<Cmd> {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Esc => {
                self.overlay = Overlay::None;
                self.search.clear();
                vec![]
            }
            KeyCode::Up => {
                self.move_selection(-1);
                vec![]
            }
            KeyCode::Down => {
                self.move_selection(1);
                vec![]
            }
            KeyCode::Enter => {
                let cmds = self.open_selected();
                if !cmds.is_empty() {
                    self.overlay = Overlay::None;
                    self.search.clear();
                }
                cmds
            }
            KeyCode::Backspace => {
                self.search.pop();
                vec![Cmd::LoadChats(self.search.clone())]
            }
            KeyCode::Char(c) if !ctrl => {
                self.search.push(c);
                vec![Cmd::LoadChats(self.search.clone())]
            }
            _ => vec![],
        }
    }

    fn help_key(&mut self, key: KeyEvent) -> Vec<Cmd> {
        if matches!(key.code, KeyCode::Esc | KeyCode::Enter | KeyCode::Char('q')) {
            self.overlay = Overlay::None;
        }
        vec![]
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::{Efforts, MessageError};

    fn model(id: &str, tier: &str, available: bool) -> ModelInfo {
        ModelInfo {
            id: id.to_string(),
            name: id.rsplit('/').next().unwrap().to_string(),
            tier: tier.to_string(),
            efforts: None,
            available,
            reason: if available {
                None
            } else {
                Some("Set AIHUB_OPENROUTER_KEY".to_string())
            },
            output: None,
            remote: false,
        }
    }

    fn chat(id: &str, model: &str) -> Chat {
        Chat {
            id: id.to_string(),
            title: format!("title {id}"),
            model: model.to_string(),
            effort: None,
            created_at: 1,
            updated_at: 2,
            snippet: None,
        }
    }

    fn msg(role: &str, content: &str) -> Message {
        Message {
            id: format!("m{content}"),
            chat_id: "c1".to_string(),
            role: role.to_string(),
            content: content.to_string(),
            model: None,
            status: "done".to_string(),
            error: None,
            created_at: 3,
            images: None,
        }
    }

    fn thinking_model() -> ModelInfo {
        ModelInfo {
            efforts: Some(Efforts {
                levels: vec!["low".into(), "medium".into(), "high".into()],
                default: Some("medium".into()),
            }),
            ..model("ollama/think", "local", true)
        }
    }

    fn app() -> App {
        let mut a = App::new("http://x".into());
        a.apply_models(Ok(Models {
            models: vec![
                model("anthropic/opus", "paid", true),
                model("openrouter/free-one", "free", false),
                ModelInfo {
                    output: Some("image".into()),
                    ..model("images/zimage", "local", true)
                },
                model("ollama/qwen3:8b", "local", true),
                thinking_model(),
            ],
            default_model: Some("ollama/qwen3:8b".into()),
        }));
        a.apply_chats(
            "",
            Ok(vec![
                chat("c1", "ollama/qwen3:8b"),
                chat("c2", "images/zimage"),
            ]),
        );
        a
    }

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn press(a: &mut App, code: KeyCode) -> Vec<Cmd> {
        a.on_key(key(code))
    }

    fn with(a: &mut App, code: KeyCode, mods: KeyModifiers) -> Vec<Cmd> {
        a.on_key(KeyEvent::new(code, mods))
    }

    fn type_text(a: &mut App, s: &str) {
        for c in s.chars() {
            press(a, KeyCode::Char(c));
        }
    }

    fn send(a: &mut App, text: &str) -> Vec<Cmd> {
        type_text(a, text);
        press(a, KeyCode::Enter)
    }

    #[test]
    fn model_list_hides_image_models_and_sorts_usable_first() {
        let a = app();
        let ids: Vec<_> = a.models.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "ollama/qwen3:8b",
                "ollama/think",
                "anthropic/opus",
                "openrouter/free-one"
            ]
        );
        assert_eq!(a.model.as_deref(), Some("ollama/qwen3:8b"));
        assert_eq!(a.conn, Conn::Ready);
    }

    #[test]
    fn first_models_failure_is_a_connection_failure_but_later_ones_are_not() {
        let mut a = App::new("http://x".into());
        a.apply_models(Err("cannot reach aihub-web at http://x".into()));
        assert_eq!(
            a.conn,
            Conn::Failed("cannot reach aihub-web at http://x".into())
        );
        let mut b = app();
        b.apply_models(Err("boom".into()));
        assert_eq!(b.conn, Conn::Ready);
        assert!(b.status.as_ref().unwrap().is_error);
        assert_eq!(b.models.len(), 4);
    }

    #[test]
    fn opening_a_chat_loads_it_and_adopts_its_model_and_effort() {
        let mut a = app();
        a.models.push(thinking_model());
        send(&mut a, "/resume");
        let cmds = press(&mut a, KeyCode::Enter);
        assert_eq!(cmds, [Cmd::LoadChat("c1".into())]);
        assert_eq!(a.overlay, Overlay::None);
        let mut c = chat("c1", "ollama/think");
        c.effort = Some("low".into());
        a.apply_chat(
            "c1",
            Ok(ChatDetail {
                chat: c,
                messages: vec![msg("user", "hi")],
            }),
        );
        assert_eq!(a.model.as_deref(), Some("ollama/think"));
        assert_eq!(a.effort.as_deref(), Some("low"));
        assert_eq!(a.messages.len(), 1);
    }

    #[test]
    fn a_reply_for_a_chat_the_user_left_is_ignored() {
        let mut a = app();
        send(&mut a, "/resume");
        press(&mut a, KeyCode::Enter); // opens c1
        send(&mut a, "/resume");
        press(&mut a, KeyCode::Down);
        press(&mut a, KeyCode::Enter); // opens c2, c1's reply is now stale
        a.apply_chat(
            "c1",
            Ok(ChatDetail {
                chat: chat("c1", "ollama/qwen3:8b"),
                messages: vec![msg("user", "old")],
            }),
        );
        assert!(a.current.is_none());
        assert!(a.messages.is_empty());
    }

    #[test]
    fn a_chat_on_an_image_model_falls_back_to_the_default_text_model() {
        let mut a = app();
        send(&mut a, "/resume");
        press(&mut a, KeyCode::Down);
        press(&mut a, KeyCode::Enter);
        a.apply_chat(
            "c2",
            Ok(ChatDetail {
                chat: chat("c2", "images/zimage"),
                messages: vec![],
            }),
        );
        assert_eq!(a.model.as_deref(), Some("ollama/qwen3:8b"));
    }

    #[test]
    fn sending_starts_a_stream_and_keeps_the_text_until_confirmed() {
        let mut a = app();
        let cmds = send(&mut a, "hello there");
        assert_eq!(
            cmds,
            [Cmd::Send(SendRequest {
                chat_id: None,
                text: "hello there".into(),
                model: "ollama/qwen3:8b".into(),
                effort: None
            })]
        );
        assert!(a.input.is_empty());
        assert!(a.stream.is_some());
        assert_eq!(a.pending_user.as_deref(), Some("hello there"));
        // a second send while the reply streams is refused
        type_text(&mut a, "more");
        assert!(press(&mut a, KeyCode::Enter).is_empty());
        assert!(a.status.as_ref().unwrap().is_error);
        assert_eq!(a.input, "more");
    }

    #[test]
    fn an_empty_message_is_never_sent() {
        let mut a = app();
        assert!(send(&mut a, "   ").is_empty());
        assert!(a.stream.is_none());
    }

    #[test]
    fn an_unavailable_model_is_refused_with_its_reason_and_the_text_is_kept() {
        let mut a = app();
        a.model = Some("openrouter/free-one".into());
        let cmds = send(&mut a, "hi");
        assert!(cmds.is_empty());
        assert!(
            a.status
                .as_ref()
                .unwrap()
                .text
                .contains("Set AIHUB_OPENROUTER_KEY")
        );
        assert_eq!(a.input, "hi");
        assert!(a.stream.is_none());
    }

    #[test]
    fn a_paid_model_asks_once_then_remembers() {
        let mut a = app();
        a.model = Some("anthropic/opus".into());
        assert!(send(&mut a, "hi").is_empty());
        assert_eq!(
            a.overlay,
            Overlay::Confirm(Confirm::PaidSend {
                model: "anthropic/opus".into()
            })
        );
        assert_eq!(a.input, "hi");

        press(&mut a, KeyCode::Char('n'));
        assert_eq!(a.overlay, Overlay::None);
        assert!(a.stream.is_none());

        press(&mut a, KeyCode::Enter);
        let cmds = press(&mut a, KeyCode::Char('y'));
        assert!(
            matches!(cmds.as_slice(), [Cmd::Send(r)] if r.model == "anthropic/opus" && r.text == "hi")
        );

        // after the reply, the same paid model no longer asks
        a.apply_event(Event::Chat {
            chat: chat("c9", "anthropic/opus"),
            user: None,
        });
        a.apply_event(Event::Done(msg("assistant", "ok")));
        let cmds = send(&mut a, "again");
        assert!(matches!(cmds.as_slice(), [Cmd::Send(_)]));
    }

    #[test]
    fn approving_one_paid_model_does_not_approve_another() {
        let mut a = app();
        a.models.push(ModelInfo {
            remote: true,
            ..model("ollama/big:cloud", "local", true)
        });
        a.model = Some("anthropic/opus".into());
        send(&mut a, "hi");
        let cmds = press(&mut a, KeyCode::Char('y'));
        assert!(matches!(cmds.as_slice(), [Cmd::Send(_)]));
        a.apply_event(Event::Chat {
            chat: chat("c9", "m"),
            user: None,
        });
        a.apply_event(Event::Done(msg("assistant", "ok")));

        a.model = Some("ollama/big:cloud".into());
        assert!(send(&mut a, "again").is_empty());
        assert_eq!(
            a.overlay,
            Overlay::Confirm(Confirm::PaidSend {
                model: "ollama/big:cloud".into()
            })
        );
    }

    #[test]
    fn a_remote_ollama_model_counts_as_leaving_the_machine() {
        let mut a = app();
        a.models.push(ModelInfo {
            remote: true,
            ..model("ollama/big:cloud", "local", true)
        });
        a.model = Some("ollama/big:cloud".into());
        a.model = Some("ollama/big:cloud".into());
        assert!(send(&mut a, "hi").is_empty());
        assert!(matches!(
            a.overlay,
            Overlay::Confirm(Confirm::PaidSend { .. })
        ));
    }

    #[test]
    fn stream_events_build_the_conversation() {
        let mut a = app();
        send(&mut a, "hi");
        let cmds = a.apply_event(Event::Chat {
            chat: chat("c9", "ollama/qwen3:8b"),
            user: Some(msg("user", "hi")),
        });
        assert_eq!(cmds, [Cmd::LoadChats(String::new())]);
        assert_eq!(a.current.as_ref().unwrap().id, "c9");
        assert!(a.pending_user.is_none());
        a.apply_event(Event::Think("hmm".into()));
        a.apply_event(Event::Text("Hel".into()));
        a.apply_event(Event::Text("lo".into()));
        assert_eq!(a.stream.as_ref().unwrap().text, "Hello");
        assert_eq!(a.stream.as_ref().unwrap().think_chars, 3);
        let cmds = a.apply_event(Event::Done(msg("assistant", "Hello")));
        assert_eq!(cmds, [Cmd::LoadChats(String::new())]);
        assert!(a.stream.is_none());
        assert_eq!(a.messages.len(), 2);
        // the sidebar selection follows the new chat once the list reloads
        a.apply_chats("", Ok(vec![chat("c1", "m"), chat("c9", "m")]));
        assert_eq!(a.selected_chat().unwrap().id, "c9");
    }

    #[test]
    fn events_after_a_stop_are_ignored() {
        let mut a = app();
        send(&mut a, "hi");
        press(&mut a, KeyCode::Esc);
        assert!(a.apply_event(Event::Text("late".into())).is_empty());
        assert!(
            a.apply_event(Event::Done(msg("assistant", "late")))
                .is_empty()
        );
        assert!(a.messages.is_empty());
    }

    #[test]
    fn stopping_before_the_server_answers_gives_the_text_back() {
        let mut a = app();
        send(&mut a, "draft");
        let cmds = press(&mut a, KeyCode::Esc);
        assert_eq!(cmds, [Cmd::Stop(None)]);
        assert_eq!(a.input, "draft");
        assert!(a.stream.is_none());
    }

    #[test]
    fn stopping_an_existing_chat_reloads_it_to_show_the_stored_partial_reply() {
        let mut a = app();
        send(&mut a, "hi");
        a.apply_event(Event::Chat {
            chat: chat("c9", "ollama/qwen3:8b"),
            user: Some(msg("user", "hi")),
        });
        a.apply_event(Event::Text("partial".into()));
        let cmds = press(&mut a, KeyCode::Esc);
        assert_eq!(cmds, [Cmd::Stop(Some("c9".into()))]);
        assert!(a.input.is_empty());
        a.apply_chat(
            "c9",
            Ok(ChatDetail {
                chat: chat("c9", "ollama/qwen3:8b"),
                messages: vec![msg("user", "hi"), msg("assistant", "partial")],
            }),
        );
        assert_eq!(a.messages.len(), 2);
    }

    #[test]
    fn a_failed_send_restores_the_text_and_reports_the_error() {
        let mut a = app();
        send(&mut a, "hi");
        let cmds = a.stream_ended(Err("Set AIHUB_OPENROUTER_KEY (HTTP 400)".into()));
        assert!(cmds.is_empty());
        assert_eq!(a.input, "hi");
        assert!(a.status.as_ref().unwrap().is_error);
        assert!(a.stream.is_none());
    }

    #[test]
    fn a_dropped_stream_in_a_known_chat_reloads_it() {
        let mut a = app();
        send(&mut a, "hi");
        a.apply_event(Event::Chat {
            chat: chat("c9", "m"),
            user: Some(msg("user", "hi")),
        });
        let cmds = a.stream_ended(Err("the reply stream ended early".into()));
        assert_eq!(cmds, [Cmd::LoadChat("c9".into())]);
        assert!(a.input.is_empty());
    }

    #[test]
    fn an_error_event_keeps_the_partial_message_and_shows_the_error() {
        let mut a = app();
        send(&mut a, "hi");
        a.apply_event(Event::Chat {
            chat: chat("c9", "m"),
            user: Some(msg("user", "hi")),
        });
        let mut failed = msg("assistant", "half");
        failed.status = "error".into();
        failed.error = Some(MessageError {
            code: "provider".into(),
            message: "model crashed".into(),
        });
        a.apply_event(Event::Error(failed));
        assert_eq!(a.status.as_ref().unwrap().text, "model crashed");
        assert_eq!(a.messages.last().unwrap().status, "error");
        assert!(a.stream.is_none());
    }

    #[test]
    fn ctrl_c_quits_when_idle_and_stops_a_reply_otherwise() {
        let mut a = app();
        assert_eq!(
            with(&mut a, KeyCode::Char('c'), KeyModifiers::CONTROL),
            [Cmd::Quit]
        );
        send(&mut a, "hi");
        assert_eq!(
            with(&mut a, KeyCode::Char('c'), KeyModifiers::CONTROL),
            [Cmd::Stop(None)]
        );
    }

    #[test]
    fn q_is_text_in_the_message_box_and_only_quits_on_the_failed_screen() {
        let mut a = app();
        assert!(press(&mut a, KeyCode::Char('q')).is_empty());
        assert_eq!(a.input, "q");

        let mut failed = App::new("http://x".into());
        failed.apply_models(Err("down".into()));
        assert!(press(&mut failed, KeyCode::Char('x')).is_empty());
        assert!(failed.input.is_empty(), "keys must not type on that screen");
        assert_eq!(press(&mut failed, KeyCode::Char('q')), [Cmd::Quit]);
        let cmds = press(&mut failed, KeyCode::Char('r'));
        assert_eq!(cmds, [Cmd::LoadModels, Cmd::LoadChats(String::new())]);
        assert_eq!(failed.conn, Conn::Connecting);
    }

    #[test]
    fn newlines_come_from_alt_enter_ctrl_j_and_paste_never_send() {
        let mut a = app();
        type_text(&mut a, "a");
        assert!(with(&mut a, KeyCode::Enter, KeyModifiers::ALT).is_empty());
        type_text(&mut a, "b");
        with(&mut a, KeyCode::Char('j'), KeyModifiers::CONTROL);
        a.on_paste("c\r\nd");
        assert_eq!(a.input, "a\nb\nc\n\nd");
        assert!(a.stream.is_none());
    }

    #[test]
    fn ctrl_w_deletes_a_word_and_ctrl_u_clears() {
        let mut a = app();
        type_text(&mut a, "one two three");
        with(&mut a, KeyCode::Char('w'), KeyModifiers::CONTROL);
        assert_eq!(a.input, "one two ");
        with(&mut a, KeyCode::Char('w'), KeyModifiers::CONTROL);
        assert_eq!(a.input, "one ");
        with(&mut a, KeyCode::Char('u'), KeyModifiers::CONTROL);
        assert_eq!(a.input, "");
    }

    #[test]
    fn effort_cycles_from_the_default_and_is_sent_only_when_the_model_has_one() {
        let mut a = app();
        a.model = Some("ollama/think".into());
        assert_eq!(a.effective_effort().as_deref(), Some("medium"));
        with(&mut a, KeyCode::Char('e'), KeyModifiers::CONTROL);
        assert_eq!(a.effective_effort().as_deref(), Some("high"));
        with(&mut a, KeyCode::Char('e'), KeyModifiers::CONTROL);
        assert_eq!(a.effective_effort().as_deref(), Some("low"));
        let cmds = send(&mut a, "x");
        assert!(matches!(cmds.as_slice(), [Cmd::Send(r)] if r.effort.as_deref() == Some("low")));

        let mut b = app();
        with(&mut b, KeyCode::Char('e'), KeyModifiers::CONTROL);
        assert!(b.status.as_ref().unwrap().text.contains("no intensity"));
        let cmds = send(&mut b, "x");
        assert!(matches!(cmds.as_slice(), [Cmd::Send(r)] if r.effort.is_none()));
    }

    #[test]
    fn picking_a_model_resets_effort_and_refuses_unavailable_ones() {
        let mut a = app();
        a.model = Some("ollama/think".into());
        a.effort = Some("high".into());
        with(&mut a, KeyCode::Char('o'), KeyModifiers::CONTROL);
        assert!(matches!(a.overlay, Overlay::Models { cursor: 1 }));
        press(&mut a, KeyCode::Up);
        press(&mut a, KeyCode::Enter);
        assert_eq!(a.overlay, Overlay::None);
        assert_eq!(a.model.as_deref(), Some("ollama/qwen3:8b"));
        assert_eq!(a.effort, None);

        with(&mut a, KeyCode::Char('o'), KeyModifiers::CONTROL);
        for _ in 0..10 {
            press(&mut a, KeyCode::Down);
        }
        press(&mut a, KeyCode::Enter);
        assert!(
            matches!(a.overlay, Overlay::Models { .. }),
            "an unavailable model must not be picked"
        );
        assert_eq!(a.model.as_deref(), Some("ollama/qwen3:8b"));
        assert!(a.status.as_ref().unwrap().is_error);
    }

    #[test]
    fn delete_needs_an_open_chat_asks_first_and_clears_it() {
        let mut a = app();
        assert!(send(&mut a, "/delete").is_empty());
        assert!(a.status.as_ref().unwrap().is_error);
        assert_eq!(
            a.input, "/delete",
            "a failed command leaves the text to fix"
        );
        assert_eq!(a.overlay, Overlay::None);

        a.input.clear();
        a.current = Some(chat("c1", "m"));
        a.messages = vec![msg("user", "x")];
        assert!(send(&mut a, "/delete").is_empty());
        assert!(
            matches!(a.overlay, Overlay::Confirm(Confirm::DeleteChat { ref id, .. }) if id == "c1")
        );
        assert!(a.input.is_empty());
        press(&mut a, KeyCode::Char('n'));
        assert_eq!(a.overlay, Overlay::None);

        send(&mut a, "/delete");
        assert_eq!(
            press(&mut a, KeyCode::Char('y')),
            [Cmd::Delete("c1".into())]
        );

        let cmds = a.deleted("c1", Ok(()));
        assert_eq!(cmds, [Cmd::LoadChats(String::new())]);
        assert!(a.current.is_none() && a.messages.is_empty());

        let cmds = a.deleted("c1", Err("HTTP 500".into()));
        assert!(cmds.is_empty());
        assert!(a.status.as_ref().unwrap().is_error);
    }

    #[test]
    fn resume_searches_on_the_server_as_you_type_and_escape_closes_it() {
        let mut a = app();
        assert_eq!(send(&mut a, "/resume eag"), [Cmd::LoadChats("eag".into())]);
        assert_eq!(a.overlay, Overlay::Resume);
        assert_eq!(a.search, "eag");
        assert!(a.input.is_empty());
        assert_eq!(
            press(&mut a, KeyCode::Char('l')),
            [Cmd::LoadChats("eagl".into())]
        );
        assert_eq!(
            press(&mut a, KeyCode::Backspace),
            [Cmd::LoadChats("eag".into())]
        );
        assert_eq!(a.on_paste("le\nx"), [Cmd::LoadChats("eagle x".into())]);
        assert!(a.input.is_empty(), "typing goes to the search, not the box");

        assert!(press(&mut a, KeyCode::Esc).is_empty());
        assert_eq!(a.overlay, Overlay::None);
        assert!(a.search.is_empty());
    }

    #[test]
    fn a_reply_for_an_older_search_is_dropped() {
        let mut a = app();
        send(&mut a, "/resume");
        press(&mut a, KeyCode::Char('e'));
        press(&mut a, KeyCode::Char('a'));
        a.apply_chats("e", Ok(vec![chat("old", "m")]));
        assert_eq!(
            a.chats.len(),
            2,
            "the reply for \"e\" must not replace the list"
        );
        a.apply_chats("ea", Ok(vec![chat("c1", "m")]));
        assert_eq!(a.chats.len(), 1);
        // closing the picker also drops a reply that arrives afterwards
        press(&mut a, KeyCode::Esc);
        a.apply_chats("ea", Ok(vec![]));
        assert_eq!(a.chats.len(), 1);
    }

    #[test]
    fn enter_in_the_picker_with_no_chats_keeps_it_open() {
        let mut a = app();
        send(&mut a, "/resume zzz");
        a.apply_chats("zzz", Ok(vec![]));
        assert!(press(&mut a, KeyCode::Enter).is_empty());
        assert_eq!(a.overlay, Overlay::Resume);
    }

    #[test]
    fn picker_selection_survives_a_reload_and_clamps_at_the_ends() {
        let mut a = app();
        send(&mut a, "/resume");
        press(&mut a, KeyCode::Up);
        assert_eq!(a.list.selected(), Some(0));
        press(&mut a, KeyCode::Down);
        press(&mut a, KeyCode::Down);
        assert_eq!(a.list.selected(), Some(1));
        a.apply_chats(
            "",
            Ok(vec![chat("c0", "m"), chat("c1", "m"), chat("c2", "m")]),
        );
        assert_eq!(a.selected_chat().unwrap().id, "c2");
        a.apply_chats("", Ok(vec![]));
        assert_eq!(a.list.selected(), None);
    }

    #[test]
    fn commands_that_change_the_conversation_are_refused_while_a_reply_streams() {
        let mut a = app();
        send(&mut a, "hi");
        for line in [
            "/new",
            "/resume",
            "/delete",
            "/model",
            "/effort high",
            "/retry",
        ] {
            type_text(&mut a, line);
            assert!(press(&mut a, KeyCode::Enter).is_empty(), "{line}");
            assert!(a.status.as_ref().unwrap().is_error, "{line}");
            assert_eq!(a.input, line, "{line} keeps its text");
            assert_eq!(a.overlay, Overlay::None, "{line}");
            a.input.clear();
        }
        assert!(a.stream.is_some());
        // help and quit still work
        send(&mut a, "/help");
        assert_eq!(a.overlay, Overlay::Help);
        press(&mut a, KeyCode::Esc);
        assert_eq!(send(&mut a, "/quit"), [Cmd::Quit]);
    }

    #[test]
    fn page_keys_scroll_the_transcript() {
        let mut a = app();
        press(&mut a, KeyCode::PageUp);
        assert_eq!(a.scroll_back, 10);
        press(&mut a, KeyCode::PageDown);
        assert_eq!(a.scroll_back, 0);
    }

    fn menu_names(a: &App) -> Vec<&'static str> {
        a.menu_matches().iter().map(|c| c.name).collect()
    }

    fn sent_text(cmds: &[Cmd]) -> Option<&str> {
        match cmds {
            [Cmd::Send(r)] => Some(r.text.as_str()),
            _ => None,
        }
    }

    #[test]
    fn a_leading_slash_opens_the_menu_and_typing_narrows_it() {
        let mut a = app();
        type_text(&mut a, "/");
        assert_eq!(
            menu_names(&a),
            [
                "model", "effort", "new", "resume", "delete", "retry", "help", "quit"
            ]
        );
        type_text(&mut a, "re");
        assert_eq!(menu_names(&a), ["resume", "retry"]);
        press(&mut a, KeyCode::Backspace);
        press(&mut a, KeyCode::Backspace);
        press(&mut a, KeyCode::Char('c'));
        assert_eq!(menu_names(&a), ["new"], "aliases match too (/clear)");
        press(&mut a, KeyCode::Char('x'));
        assert!(menu_names(&a).is_empty());
    }

    #[test]
    fn the_menu_is_closed_for_ordinary_text_arguments_and_double_slashes() {
        let mut a = app();
        type_text(&mut a, "hello /model");
        assert!(menu_names(&a).is_empty());
        a.input = "/model ".into();
        assert!(menu_names(&a).is_empty(), "a space ends the command name");
        a.input = "//model".into();
        assert!(menu_names(&a).is_empty());
        a.input = "/mo".into();
        assert_eq!(menu_names(&a), ["model"]);
        a.overlay = Overlay::Help;
        assert!(menu_names(&a).is_empty(), "no menu under an overlay");
    }

    #[test]
    fn arrows_move_the_menu_and_enter_runs_the_highlighted_command() {
        let mut a = app();
        type_text(&mut a, "/");
        press(&mut a, KeyCode::Up);
        assert_eq!(a.menu_cursor, 0);
        press(&mut a, KeyCode::Down);
        press(&mut a, KeyCode::Down);
        assert_eq!(a.menu_cursor, 2);
        for _ in 0..20 {
            press(&mut a, KeyCode::Down);
        }
        assert_eq!(a.menu_cursor, 7, "the cursor stops on the last row");
        press(&mut a, KeyCode::Up);
        assert_eq!(press(&mut a, KeyCode::Enter), vec![], "help is row 6");
        assert_eq!(a.overlay, Overlay::Help);
        assert!(a.input.is_empty());
    }

    #[test]
    fn typing_restarts_the_menu_from_its_first_row() {
        let mut a = app();
        type_text(&mut a, "/");
        press(&mut a, KeyCode::Down);
        press(&mut a, KeyCode::Down);
        type_text(&mut a, "r");
        assert_eq!(a.menu_cursor, 0);
        assert_eq!(menu_names(&a), ["resume", "retry"]);
    }

    #[test]
    fn enter_on_a_partial_name_runs_the_first_match_and_tab_completes_it() {
        let mut a = app();
        type_text(&mut a, "/mo");
        press(&mut a, KeyCode::Tab);
        assert_eq!(a.input, "/model ");
        assert!(menu_names(&a).is_empty());
        a.input.clear();
        type_text(&mut a, "/mo");
        assert!(press(&mut a, KeyCode::Enter).is_empty());
        assert!(matches!(a.overlay, Overlay::Models { .. }));
        assert!(a.input.is_empty());
    }

    #[test]
    fn escape_closes_the_menu_and_the_text_is_then_a_message() {
        let mut a = app();
        type_text(&mut a, "/n");
        assert_eq!(menu_names(&a), ["new"]);
        assert!(press(&mut a, KeyCode::Esc).is_empty());
        assert!(menu_names(&a).is_empty());
        assert_eq!(a.input, "/n", "Esc does not erase what was typed");
        let cmds = press(&mut a, KeyCode::Enter);
        assert_eq!(sent_text(&cmds), Some("/n"));
        // typing something else brings the menu back
        let mut b = app();
        type_text(&mut b, "/n");
        press(&mut b, KeyCode::Esc);
        press(&mut b, KeyCode::Backspace);
        assert_eq!(menu_names(&b).len(), 8);
    }

    #[test]
    fn an_unknown_command_is_an_error_and_is_not_sent() {
        let mut a = app();
        let cmds = send(&mut a, "/foo bar");
        assert!(cmds.is_empty());
        assert!(a.stream.is_none());
        let status = a.status.as_ref().unwrap();
        assert!(status.is_error);
        assert!(
            status.text.contains("unknown command /foo"),
            "{}",
            status.text
        );
        assert_eq!(a.input, "/foo bar");
    }

    #[test]
    fn paths_double_slashes_and_multiline_text_are_messages_not_commands() {
        let mut a = app();
        let cmds = send(&mut a, "/etc/hosts has what in it");
        assert_eq!(sent_text(&cmds), Some("/etc/hosts has what in it"));

        let mut b = app();
        let cmds = send(&mut b, "//help me");
        assert_eq!(sent_text(&cmds), Some("/help me"));
        assert_eq!(b.pending_user.as_deref(), Some("/help me"));

        let mut c = app();
        type_text(&mut c, "/model");
        with(&mut c, KeyCode::Char('j'), KeyModifiers::CONTROL);
        type_text(&mut c, "is a command");
        let cmds = press(&mut c, KeyCode::Enter);
        assert_eq!(sent_text(&cmds), Some("/model\nis a command"));
        assert!(!matches!(c.overlay, Overlay::Models { .. }));
    }

    #[test]
    fn a_message_that_starts_with_a_slash_comes_back_as_an_escaped_draft() {
        let mut a = app();
        send(&mut a, "//help me");
        press(&mut a, KeyCode::Esc);
        assert_eq!(a.input, "//help me", "resending it must not run /help");

        let mut b = app();
        send(&mut b, "//help me");
        b.stream_ended(Err("HTTP 500".into()));
        assert_eq!(b.input, "//help me");
        let cmds = press(&mut b, KeyCode::Enter);
        assert_eq!(sent_text(&cmds), Some("/help me"));
    }

    #[test]
    fn a_paid_model_confirmation_still_sends_the_escaped_text() {
        let mut a = app();
        a.model = Some("anthropic/opus".into());
        assert!(send(&mut a, "//x").is_empty());
        let cmds = press(&mut a, KeyCode::Char('y'));
        assert_eq!(sent_text(&cmds), Some("/x"));
    }

    #[test]
    fn model_with_a_name_switches_by_exact_or_unique_partial_match() {
        let mut a = app();
        assert!(send(&mut a, "/model think").is_empty());
        assert_eq!(a.model.as_deref(), Some("ollama/think"));
        assert!(a.input.is_empty());
        assert_eq!(a.status.as_ref().unwrap().text, "model: think");

        send(&mut a, "/model QWEN");
        assert_eq!(a.model.as_deref(), Some("ollama/qwen3:8b"));

        send(&mut a, "/model anthropic/opus");
        assert_eq!(a.model.as_deref(), Some("anthropic/opus"));
        assert_eq!(a.overlay, Overlay::None, "a named switch opens no picker");
    }

    #[test]
    fn an_exact_model_name_wins_over_longer_names_that_contain_it() {
        let mut a = app();
        a.models.push(model("ollama/think-big", "local", true));
        send(&mut a, "/model think");
        assert_eq!(a.model.as_deref(), Some("ollama/think"));
        assert!(send(&mut a, "/model thin").is_empty());
        assert!(a.status.as_ref().unwrap().text.contains("matches 2 models"));
    }

    #[test]
    fn model_with_a_bad_name_changes_nothing_and_keeps_the_text() {
        let mut a = app();
        a.effort = Some("high".into());
        for (line, expect) in [
            ("/model nothing-like-it", "no model matches"),
            ("/model o", "matches 4 models"),
            ("/model free", "can't be used: Set AIHUB_OPENROUTER_KEY"),
        ] {
            assert!(send(&mut a, line).is_empty(), "{line}");
            let status = a.status.as_ref().unwrap();
            assert!(
                status.is_error && status.text.contains(expect),
                "{line}: {}",
                status.text
            );
            assert_eq!(a.input, line);
            assert_eq!(a.model.as_deref(), Some("ollama/qwen3:8b"), "{line}");
            a.input.clear();
        }
        assert_eq!(a.effort.as_deref(), Some("high"));
    }

    #[test]
    fn switching_model_by_name_resets_effort_but_reselecting_the_same_one_keeps_it() {
        let mut a = app();
        send(&mut a, "/model think");
        send(&mut a, "/effort high");
        assert_eq!(a.effort.as_deref(), Some("high"));
        send(&mut a, "/model think");
        assert_eq!(a.effort.as_deref(), Some("high"));
        send(&mut a, "/model qwen");
        assert_eq!(a.effort, None);
    }

    #[test]
    fn effort_takes_a_level_or_cycles() {
        let mut a = app();
        send(&mut a, "/model think");
        send(&mut a, "/effort LOW");
        assert_eq!(a.effective_effort().as_deref(), Some("low"));
        assert!(a.input.is_empty());
        send(&mut a, "/intensity");
        assert_eq!(a.effective_effort().as_deref(), Some("medium"), "cycles on");

        assert!(send(&mut a, "/effort extreme").is_empty());
        let text = a.status.as_ref().unwrap().text.clone();
        assert!(text.contains("low, medium, high"), "{text}");
        assert_eq!(a.effective_effort().as_deref(), Some("medium"));

        let mut b = app();
        assert!(send(&mut b, "/effort high").is_empty());
        assert!(b.status.as_ref().unwrap().text.contains("no intensity"));
        assert_eq!(b.input, "/effort high");
    }

    #[test]
    fn new_starts_a_fresh_chat_on_the_default_model() {
        let mut a = app();
        a.current = Some(chat("c1", "m"));
        a.messages = vec![msg("user", "x")];
        a.model = Some("ollama/think".into());
        a.effort = Some("low".into());
        assert!(send(&mut a, "/new").is_empty());
        assert!(a.current.is_none() && a.messages.is_empty());
        assert_eq!(a.model.as_deref(), Some("ollama/qwen3:8b"));
        assert_eq!(a.effort, None);
        a.current = Some(chat("c1", "m"));
        send(&mut a, "/clear");
        assert!(a.current.is_none());
        let cmds = send(&mut a, "hi");
        assert!(matches!(cmds.as_slice(), [Cmd::Send(r)] if r.chat_id.is_none()));
    }

    #[test]
    fn sending_in_an_opened_chat_appends_to_it() {
        let mut a = app();
        send(&mut a, "/resume");
        press(&mut a, KeyCode::Enter);
        a.apply_chat(
            "c1",
            Ok(ChatDetail {
                chat: chat("c1", "ollama/qwen3:8b"),
                messages: vec![],
            }),
        );
        let cmds = send(&mut a, "more");
        assert!(matches!(cmds.as_slice(), [Cmd::Send(r)] if r.chat_id.as_deref() == Some("c1")));
    }

    #[test]
    fn sending_is_refused_while_an_opened_chat_is_still_loading() {
        let mut a = app();
        send(&mut a, "/resume");
        press(&mut a, KeyCode::Enter);
        assert!(send(&mut a, "too soon").is_empty());
        assert!(a.status.as_ref().unwrap().text.contains("still loading"));
        assert_eq!(a.input, "too soon");
    }

    #[test]
    fn help_opens_an_overlay_that_takes_the_keys_until_closed() {
        let mut a = app();
        assert!(send(&mut a, "/help").is_empty());
        assert_eq!(a.overlay, Overlay::Help);
        type_text(&mut a, "abc");
        assert!(a.input.is_empty());
        press(&mut a, KeyCode::Esc);
        assert_eq!(a.overlay, Overlay::None);
        type_text(&mut a, "abc");
        assert_eq!(a.input, "abc");
    }

    #[test]
    fn quit_and_its_alias_exit_the_program() {
        assert_eq!(send(&mut app(), "/quit"), [Cmd::Quit]);
        assert_eq!(send(&mut app(), "/exit"), [Cmd::Quit]);
        assert_eq!(send(&mut app(), "/QUIT"), [Cmd::Quit]);
    }

    #[test]
    fn retry_reloads_and_a_failed_reload_does_not_strand_the_connecting_screen() {
        let mut a = app();
        let cmds = send(&mut a, "/retry");
        assert_eq!(cmds, [Cmd::LoadModels, Cmd::LoadChats(String::new())]);
        assert_eq!(a.conn, Conn::Connecting);
        a.apply_models(Err("boom".into()));
        assert_eq!(a.conn, Conn::Ready);
        assert!(a.status.as_ref().unwrap().is_error);
        assert_eq!(a.models.len(), 4, "the models loaded before stay usable");
    }

    #[test]
    fn key_releases_are_ignored() {
        let mut a = app();
        let mut k = key(KeyCode::Char('q'));
        k.kind = KeyEventKind::Release;
        assert!(a.on_key(k).is_empty());
    }
}
