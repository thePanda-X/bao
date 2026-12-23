use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use tao::event::{Event, StartCause};
use tao::event_loop::{ControlFlow, EventLoopProxy};
use tray_icon::menu::{CheckMenuItem, IsMenuItem, Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem};
use tray_icon::{TrayIcon, TrayIconBuilder};

use crate::engine::{Engine, Notice};
use crate::platform::{self, EngineThread, SingleInstance, start_at_login};
use crate::proofreader::Status;
use crate::settings::{Settings, SettingsFile, Stamp};
use crate::{Result, icon};

/// How often to look for changes to the settings file.
const SETTINGS_POLL: Duration = Duration::from_secs(1);

enum Message {
    Clicked(MenuId),
    Engine(Notice),
    SettingsFileChanged,
}

pub fn run() -> ExitCode {
    let Some(_instance) = SingleInstance::claim() else {
        platform::show_message("Corrector is already running. Look for its icon in the system tray.");
        return ExitCode::FAILURE;
    };

    let events = platform::new_event_loop::<Message>();
    let messages = events.create_proxy();
    let clicks = events.create_proxy();
    MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
        let _ = clicks.send_event(Message::Clicked(event.id));
    })));

    let mut tray = None;
    events.run(move |event, _, flow| {
        *flow = ControlFlow::Wait;
        match event {
            // macOS only accepts a tray icon once the loop is running.
            Event::NewEvents(StartCause::Init) => match Tray::new(messages.clone()) {
                Ok(new) => tray = Some(new),
                Err(error) => {
                    platform::show_message(&format!("Corrector had to stop.\n\n{error}"));
                    *flow = ControlFlow::ExitWithCode(1);
                }
            },
            Event::UserEvent(Message::Clicked(id)) => {
                if let Some(open) = &mut tray
                    && open.on_click(&id)
                {
                    // The loop ends the process without dropping anything.
                    tray = None;
                    *flow = ControlFlow::Exit;
                }
            }
            Event::UserEvent(Message::Engine(notice)) => {
                if let Some(tray) = &mut tray {
                    tray.on_notice(notice);
                }
            }
            Event::UserEvent(Message::SettingsFileChanged) => {
                if let Some(tray) = &mut tray {
                    tray.reload();
                }
            }
            _ => {}
        }
    })
}

/// The app the user was last in.
struct LastApp {
    name: String,
    display_name: String,
}

/// The tray icon and its menu. Lives on the main thread.
struct Tray {
    file: SettingsFile,
    settings: Settings,
    /// The version of the file that `settings` came from.
    stamp: Stamp,

    engine: EngineThread,
    app: Option<LastApp>,
    undone_word: Option<String>,
    is_paused: bool,

    icon: TrayIcon,
    menu: Menu,
    pause: MenuItem,
    correct_in_app: CheckMenuItem,
    never_correct: MenuItem,
    review_on_pause: CheckMenuItem,
    check_grammar: CheckMenuItem,
    ollama: Status,
    start_at_login: CheckMenuItem,
    edit_settings: MenuItem,
    exit: MenuItem,
}

impl Tray {
    fn new(messages: EventLoopProxy<Message>) -> Result<Self> {
        let file = SettingsFile::new(platform::settings_folder()?.join("settings.json"));
        let stamp = file.stamp();
        let loaded = file.load();
        let is_readable = loaded.is_ok();
        let settings = loaded.unwrap_or_default();

        watch(SettingsFile::new(file.path().to_owned()), messages.clone());
        let engine = {
            let settings = settings.clone();
            EngineThread::start(move |remote| {
                Engine::new(remote, &settings, None, move |notice| {
                    let _ = messages.send_event(Message::Engine(notice));
                })
            })?
        };

        let item = |text| MenuItem::new(text, true, None);
        let check = |text| CheckMenuItem::new(text, true, false, None);
        let menu = Menu::new();
        let tray = Self {
            file,
            settings,
            stamp,
            engine,
            app: None,
            undone_word: None,
            is_paused: false,
            icon: TrayIconBuilder::new().with_menu(Box::new(menu.clone())).build()?,
            menu,
            pause: item(""),
            correct_in_app: check(""),
            never_correct: item(""),
            review_on_pause: check("Suggest fixes when I pause"),
            check_grammar: check(""),
            ollama: Status::Ready,
            start_at_login: check(start_at_login::LABEL),
            edit_settings: item("Edit settings file"),
            exit: item("Exit"),
        };
        tray.menu.append_items(&[
            &tray.pause,
            &PredefinedMenuItem::separator(),
            &tray.review_on_pause,
            &tray.check_grammar,
            &tray.start_at_login,
            &tray.edit_settings,
            &PredefinedMenuItem::separator(),
            &tray.exit,
        ])?;
        tray.show_state()?;

        if !is_readable {
            warn("The settings file could not be read, so the default settings are in use.");
        }
        Ok(tray)
    }

    fn show_state(&self) -> Result<()> {
        self.icon.set_icon(Some(icon::draw(platform::tray_icon_size(), self.is_paused)))?;
        self.icon.set_tooltip(Some(if self.is_paused { "Corrector (paused)" } else { "Corrector" }))?;
        self.refresh_menu()
    }

    fn refresh_menu(&self) -> Result<()> {
        self.pause.set_text(if self.is_paused { "Resume" } else { "Pause" });
        if let Some(app) = &self.app {
            self.correct_in_app.set_text(format!("Correct in {}", literal(&app.display_name)));
            self.correct_in_app.set_checked(!self.settings.is_excluded(&app.name));
        }
        if let Some(word) = &self.undone_word {
            self.never_correct.set_text(format!("Never correct '{}'", literal(word)));
        }
        self.set_shown(&self.correct_in_app, 1, self.app.is_some())?;
        self.set_shown(&self.never_correct, 1 + usize::from(self.app.is_some()), self.undone_word.is_some())?;
        self.review_on_pause.set_checked(self.settings.review_on_pause);
        let can_check = self.settings.review_on_pause;
        self.check_grammar.set_enabled(can_check);
        self.check_grammar.set_checked(can_check && self.settings.check_grammar);
        let problem = match (&self.settings.ollama_model, self.ollama) {
            (Some(_), _) if !self.settings.check_grammar => String::new(),
            (Some(_), Status::NoOllama) => " (cannot reach Ollama)".to_owned(),
            (Some(model), Status::NoModel) => format!(" (run: ollama pull {})", literal(model)),
            _ => String::new(),
        };
        self.check_grammar.set_text(format!("Check grammar and punctuation{problem}"));
        self.start_at_login.set_checked(start_at_login::is_enabled());
        Ok(())
    }

    fn set_shown(&self, item: &dyn IsMenuItem, position: usize, is_shown: bool) -> Result<()> {
        let was_shown = self.menu.items().iter().any(|other| other.id() == item.id());
        match (was_shown, is_shown) {
            (false, true) => self.menu.insert(item, position)?,
            (true, false) => self.menu.remove(item)?,
            _ => {}
        }
        Ok(())
    }

    fn on_notice(&mut self, notice: Notice) {
        match notice {
            Notice::AppChanged(app) => {
                self.app = Some(LastApp { display_name: app.display_name(), name: app.name });
            }
            Notice::Undone(word) => self.undone_word = Some(word),
            Notice::Failed(problem) => warn(problem),
            Notice::Ollama(status) => self.ollama = status,
        }
        report(self.refresh_menu());
    }

    /// Returns true to exit.
    fn on_click(&mut self, id: &MenuId) -> bool {
        if id == self.exit.id() {
            return true;
        }
        report(self.act_on(id));
        report(self.refresh_menu());
        false
    }

    fn act_on(&mut self, id: &MenuId) -> Result<()> {
        if id == self.pause.id() {
            self.is_paused = !self.is_paused;
            let is_paused = self.is_paused;
            self.engine.remote().post(move |engine| engine.set_paused(is_paused));
            self.show_state()
        } else if id == self.correct_in_app.id() {
            let Some(name) = self.app.as_ref().map(|app| app.name.clone()) else {
                return Ok(());
            };
            let is_excluded = !self.settings.is_excluded(&name);
            self.change(|settings| settings.set_excluded(&name, is_excluded))
        } else if id == self.never_correct.id() {
            let Some(word) = self.undone_word.clone() else {
                return Ok(());
            };
            self.change(|settings| settings.ignore_word(&word))?;
            self.undone_word = None;
            Ok(())
        } else if id == self.review_on_pause.id() {
            let review = !self.settings.review_on_pause;
            self.change(|settings| settings.review_on_pause = review)
        } else if id == self.check_grammar.id() {
            let check = !self.settings.check_grammar;
            self.change(|settings| settings.check_grammar = check)
        } else if id == self.start_at_login.id() {
            start_at_login::set_enabled(!start_at_login::is_enabled())
        } else if id == self.edit_settings.id() {
            if !self.file.path().exists() {
                self.change(|_| {})?;
            }
            platform::open_in_editor(self.file.path())
        } else {
            Ok(())
        }
    }

    fn change(&mut self, change: impl FnOnce(&mut Settings)) -> Result<()> {
        let (settings, backup) = self.file.update(change)?;
        self.stamp = self.file.stamp();
        self.apply(settings);
        if let Some(name) = backup.as_deref().and_then(|path| path.file_name()) {
            warn(format!("The old settings file could not be read. It was kept as {}.", name.display()));
        }
        Ok(())
    }

    fn apply(&mut self, settings: Settings) {
        self.settings = settings.clone();
        self.engine.remote().post(move |engine| engine.apply(&settings));
    }

    fn reload(&mut self) {
        let stamp = self.file.stamp();
        if stamp.is_none() || stamp == self.stamp {
            return;
        }
        self.stamp = stamp;
        match self.file.load() {
            Ok(settings) => {
                self.apply(settings);
                report(self.refresh_menu());
            }
            Err(_) => warn("The settings file has a mistake in it, so the change was not used."),
        }
    }
}

/// Uses a thread because the event loop's own timer stops after a menu has been open.
fn watch(file: SettingsFile, messages: EventLoopProxy<Message>) {
    std::thread::spawn(move || {
        let mut reported = file.stamp();
        let mut previous = reported;
        loop {
            std::thread::sleep(SETTINGS_POLL);
            let stamp = file.stamp();
            // A file that changed since the last look may still be half written.
            if stamp != reported && stamp == previous {
                reported = stamp;
                if messages.send_event(Message::SettingsFileChanged).is_err() {
                    return;
                }
            }
            previous = stamp;
        }
    });
}

/// Menus treat a single & as the mark of a shortcut key.
fn literal(text: &str) -> String {
    text.replace('&', "&&")
}

fn report(result: Result<()>) {
    if let Err(error) = result {
        warn(error.to_string());
    }
}

fn warn(text: impl Into<String>) {
    let text = text.into();
    std::thread::spawn(move || platform::show_message(&text));
}
