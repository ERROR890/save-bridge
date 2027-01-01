use native_windows_gui as nwg;
use nwg::{Event::*, WindowFlags as W};
use std::{
    cell::{Cell, RefCell},
    os::windows::process::CommandExt,
    process::Command,
    sync::mpsc,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Migrate,
    Scan,
    Verify,
    Restore,
}
const MODES: [Mode; 4] = [Mode::Migrate, Mode::Scan, Mode::Verify, Mode::Restore];
impl Mode {
    fn labels(self) -> &'static [&'static str] {
        match self {
            Self::Migrate => &[
                "Source folder",
                "Destination folder",
                "Source profile",
                "Target profile",
            ],
            Self::Scan => &["Game folder"],
            Self::Verify => &["Save folder or ID", "Game folder"],
            Self::Restore => &["Backup folder"],
        }
    }
    fn hint(self) -> &'static str {
        match self {
            Self::Migrate => "Profiles are optional. Preview before copying.",
            Self::Scan => "Choose a game folder or leave blank for defaults.",
            Self::Verify => "Game folder is optional for family IDs.",
            Self::Restore => "Choose a timestamp folder under backups.",
        }
    }
    fn writable(self) -> bool {
        matches!(self, Self::Migrate | Self::Restore)
    }
}
fn arguments(mode: Mode, values: &[String], apply: bool) -> anyhow::Result<Vec<String>> {
    let first = values[0].trim();
    let second = values[1].trim();
    let write = if apply { "--apply" } else { "--dry-run" };
    match mode {
        Mode::Scan => {
            return Ok(vec![
                "scan".into(),
                format!("--dir={}", if first.is_empty() { "." } else { first }),
            ]);
        }
        Mode::Verify => {
            if first.contains(['/', char::from(92), ':']) || first == "." {
                return Ok(vec!["verify".into(), format!("--dir={first}")]);
            }
            anyhow::ensure!(
                !first.is_empty(),
                "Choose a save folder or enter a family ID."
            );
            return Ok(vec![
                "verify".into(),
                format!("--family={first}"),
                format!("--dir={}", if second.is_empty() { "." } else { second }),
            ]);
        }
        Mode::Restore => {
            anyhow::ensure!(!first.is_empty(), "Select a backup folder.");
            let path = std::path::Path::new(first);
            super::validate(path)?;
            let id = if path.is_absolute() {
                let base = super::existing(std::path::Path::new("backups"))?;
                super::existing(path)?
                    .strip_prefix(base)
                    .map_err(|_| anyhow::anyhow!("Select a folder inside ./backups."))?
                    .to_owned()
            } else {
                path.strip_prefix("backups").unwrap_or(path).to_owned()
            };
            let id = id.to_string_lossy().replace(char::from(92), "/");
            return Ok(vec![
                "restore".into(),
                format!("--backup={id}"),
                write.into(),
            ]);
        }
        Mode::Migrate => anyhow::ensure!(
            !first.is_empty() && !second.is_empty(),
            "Select both folders."
        ),
    }
    let mut args = vec!["migrate".into()];
    for (flag, value) in ["--from", "--to", "--profile", "--target-profile"]
        .iter()
        .zip(values)
    {
        if !value.trim().is_empty() {
            args.push(format!("{flag}={}", value.trim()))
        }
    }
    args.push(write.into());
    Ok(args)
}
pub fn run() -> anyhow::Result<()> {
    // Detach only in window mode. CLI commands retain their console.
    unsafe {
        windows_sys::Win32::System::Console::FreeConsole();
    }
    nwg::init()?;
    nwg::Font::set_global_family("Segoe UI")?;
    let mut win = nwg::Window::default();
    nwg::Window::builder()
        .title("Save Bridge")
        .size((640, 476))
        .flags(W::WINDOW | W::VISIBLE | W::MINIMIZE_BOX)
        .center(true)
        .build(&mut win)?;
    let mut labels = vec![];
    let mut inputs = vec![];
    let mut buttons = vec![];
    for (i, title) in [
        "Source folder",
        "Destination folder",
        "Source profile",
        "Target profile",
    ]
    .iter()
    .enumerate()
    {
        let y = 64 + i as i32 * 36;
        let mut label = nwg::Label::default();
        nwg::Label::builder()
            .parent(&win)
            .position((16, y + 3))
            .size((134, 24))
            .text(title)
            .build(&mut label)?;
        labels.push(label);
        let mut input = nwg::TextInput::default();
        nwg::TextInput::builder()
            .parent(&win)
            .position((152, y))
            .size((374, 26))
            .build(&mut input)?;
        inputs.push(input);
    }
    for (title, x, y) in [
        ("Browse...", 534, 64),
        ("Browse...", 534, 100),
        ("Preview", 436, 214),
        ("Apply", 534, 214),
    ] {
        let mut b = nwg::Button::default();
        nwg::Button::builder()
            .parent(&win)
            .position((x, y))
            .size((90, 28))
            .text(title)
            .build(&mut b)?;
        buttons.push(b);
    }
    buttons[3].set_enabled(false);
    let mode = Cell::new(Mode::Migrate);
    let mut tabs = vec![];
    for (i, name) in ["Migrate", "Scan", "Verify", "Restore"].iter().enumerate() {
        let mut tab = nwg::Button::default();
        nwg::Button::builder()
            .parent(&win)
            .position((16 + i as i32 * 154, 16))
            .size((146, 32))
            .text(name)
            .build(&mut tab)?;
        tab.set_enabled(i != 0);
        tabs.push(tab);
    }
    let saved = RefCell::new(vec![vec![String::new(); 4]; 4]);
    let mut status = nwg::Label::default();
    nwg::Label::builder()
        .parent(&win)
        .position((16, 219))
        .size((410, 24))
        .text("Profiles are optional. Preview before copying.")
        .build(&mut status)?;
    let mut log = nwg::TextBox::default();
    nwg::TextBox::builder()
        .parent(&win)
        .position((16, 252))
        .size((608, 208))
        .readonly(true)
        .limit(16_000_000)
        .flags(nwg::TextBoxFlags::VISIBLE | nwg::TextBoxFlags::VSCROLL)
        .build(&mut log)?;
    let mut picker = nwg::FileDialog::default();
    nwg::FileDialog::builder()
        .action(nwg::FileDialogAction::OpenDirectory)
        .build(&mut picker)?;
    let mut notice = nwg::Notice::default();
    nwg::Notice::builder().parent(&win).build(&mut notice)?;
    let (tx, rx) = mpsc::channel();
    let busy = Cell::new(false);
    let approved = RefCell::new(Vec::<String>::new());
    let handle = win.handle;
    let handler = nwg::full_bind_event_handler(&handle, move |evt, data, h| {
        let values = || inputs.iter().map(|v| v.text()).collect::<Vec<_>>();
        match evt {
            OnWindowClose => {
                if busy.get() {
                    if let nwg::EventData::OnWindowClose(ref close) = data {
                        close.close(false)
                    }
                } else {
                    nwg::stop_thread_dispatch()
                }
            }
            OnTextInput if inputs.iter().any(|v| v.handle == h) => {
                approved.borrow_mut().clear();
                buttons[3].set_enabled(false);
                status.set_text(mode.get().hint());
                log.set_text("");
            }
            OnButtonClick if !busy.get() => {
                if let Some(i) = tabs.iter().position(|b| b.handle == h) {
                    let old = mode.replace(MODES[i]);
                    let current = mode.get();
                    saved.borrow_mut()[old as usize] = values();
                    let names = current.labels();
                    let shift = (4 - names.len() as i32) * 36;
                    status.set_position(16, 219 - shift);
                    buttons[2].set_position(436, 214 - shift);
                    buttons[3].set_position(534, 214 - shift);
                    log.set_position(16, 252 - shift);
                    log.set_size(608, 208 + shift as u32);
                    for (j, tab) in tabs.iter().enumerate() {
                        tab.set_enabled(i != j)
                    }
                    for (j, v) in inputs.iter().enumerate() {
                        let show = j < names.len();
                        labels[j].set_visible(show);
                        v.set_visible(show);
                        if show {
                            labels[j].set_text(names[j]);
                        }
                        v.set_text(&saved.borrow()[i][j]);
                    }
                    buttons[1].set_visible(names.len() > 1);
                    buttons[2].set_text(match current {
                        Mode::Scan => "Scan",
                        Mode::Verify => "Verify",
                        _ => "Preview",
                    });
                    buttons[3].set_visible(current.writable());
                    buttons[3].set_enabled(false);
                    buttons[3].set_text(if current == Mode::Restore {
                        "Restore"
                    } else {
                        "Apply"
                    });
                    approved.borrow_mut().clear();
                    status.set_text(current.hint());
                    log.set_text("");
                    return;
                }
                if let Some(i) = buttons[..2].iter().position(|b| b.handle == h) {
                    if picker.run(Some(&win))
                        && let Ok(path) = picker.get_selected_item()
                    {
                        inputs[i].set_text(&path.to_string_lossy())
                    }
                    return;
                }
                let apply = h == buttons[3].handle;
                let fields = values();
                let action = mode.get();
                let args = match arguments(action, &fields, apply) {
                    Ok(args) => args,
                    Err(e) => {
                        status.set_text("Check your selection.");
                        log.set_text(&e.to_string());
                        return;
                    }
                };
                if apply && *approved.borrow() != fields {
                    return;
                }
                busy.set(true);
                for t in &tabs {
                    t.set_enabled(false)
                }
                for b in &buttons {
                    b.set_enabled(false)
                }
                for v in &inputs {
                    v.set_enabled(false)
                }
                status.set_text(if apply {
                    "Backing up and writing files..."
                } else {
                    "Checking files..."
                });
                log.set_text("");
                let tx = tx.clone();
                let sender = notice.sender();
                std::thread::spawn(move || {
                    let result = std::env::current_exe().and_then(|exe| {
                        Command::new(exe)
                            .args(args)
                            .creation_flags(0x08000000)
                            .output()
                    });
                    let (ok, text) = match result {
                        Ok(out) => (
                            out.status.success(),
                            format!(
                                "{}{}",
                                String::from_utf8_lossy(&out.stdout),
                                String::from_utf8_lossy(&out.stderr)
                            ),
                        ),
                        Err(e) => (false, e.to_string()),
                    };
                    let _ = tx.send((apply, ok, text));
                    sender.notice();
                });
            }
            OnNotice if h == notice.handle => {
                if let Ok((apply, ok, text)) = rx.try_recv() {
                    busy.set(false);
                    let action = mode.get();
                    for (i, t) in tabs.iter().enumerate() {
                        t.set_enabled(action != MODES[i])
                    }
                    for v in &inputs {
                        v.set_enabled(true)
                    }
                    for b in &buttons[..3] {
                        b.set_enabled(true)
                    }
                    buttons[3].set_enabled(ok && !apply && action.writable());
                    if ok && !apply && action.writable() {
                        *approved.borrow_mut() = values()
                    }
                    status.set_text(if !ok {
                        "Failed. See details below."
                    } else if action == Mode::Scan {
                        "Scan complete."
                    } else if action == Mode::Verify {
                        "Verification passed."
                    } else if action == Mode::Restore {
                        if apply {
                            "Restored and verified."
                        } else {
                            "Review changes. Restore replaces the entire folder."
                        }
                    } else if apply {
                        "Copied and verified."
                    } else {
                        "Review the files. Apply will back up and copy."
                    });
                    log.set_text_unix2dos(&text);
                }
            }
            _ => (),
        }
    });
    nwg::dispatch_thread_events();
    nwg::unbind_event_handler(&handler);
    Ok(())
}
