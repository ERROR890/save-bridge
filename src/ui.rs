use native_windows_gui as nwg;
use nwg::{Event::*, WindowFlags as W};
use std::{
    cell::{Cell, RefCell},
    os::windows::process::CommandExt,
    process::Command,
    sync::mpsc,
};

fn arguments(values: &[String], apply: bool) -> Vec<String> {
    let mut args = vec!["migrate".into()];
    for (flag, value) in ["--from", "--to", "--profile", "--target-profile"]
        .iter()
        .zip(values)
    {
        if !value.trim().is_empty() {
            args.push(format!("{flag}={}", value.trim()))
        }
    }
    args.push(if apply { "--apply" } else { "--dry-run" }.into());
    args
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
        .size((640, 430))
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
        let y = 18 + i as i32 * 36;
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
        ("Browse...", 534, 18),
        ("Browse...", 534, 54),
        ("Preview", 436, 168),
        ("Apply", 534, 168),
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
    let mut status = nwg::Label::default();
    nwg::Label::builder()
        .parent(&win)
        .position((16, 173))
        .size((410, 24))
        .text("Profiles are optional. Preview before copying.")
        .build(&mut status)?;
    let mut log = nwg::TextBox::default();
    nwg::TextBox::builder()
        .parent(&win)
        .position((16, 206))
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
                status.set_text("Preview to check the file list.");
                log.set_text("");
            }
            OnButtonClick if !busy.get() => {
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
                if fields[..2].iter().any(|s| s.trim().is_empty()) {
                    status.set_text("Select both folders.");
                    return;
                }
                if apply && *approved.borrow() != fields {
                    return;
                }
                busy.set(true);
                for b in &buttons {
                    b.set_enabled(false)
                }
                for v in &inputs {
                    v.set_enabled(false)
                }
                status.set_text(if apply {
                    "Backing up and copying..."
                } else {
                    "Checking files..."
                });
                log.set_text("");
                let tx = tx.clone();
                let sender = notice.sender();
                std::thread::spawn(move || {
                    let result = std::env::current_exe().and_then(|exe| {
                        Command::new(exe)
                            .args(arguments(&fields, apply))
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
                    for v in &inputs {
                        v.set_enabled(true)
                    }
                    for b in &buttons[..3] {
                        b.set_enabled(true)
                    }
                    buttons[3].set_enabled(ok && !apply);
                    if ok && !apply {
                        *approved.borrow_mut() = values()
                    }
                    status.set_text(if !ok {
                        "Failed. See details below."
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
