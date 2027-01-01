use std::{fs, process::Command};

#[test]
fn read_only_and_private() {
    let temp = tempfile::tempdir().unwrap();
    let root = dunce::canonicalize(temp.path()).unwrap();
    let cwd = root.join("working");
    let folder = root.join("game/saves/enhanced/A/saves");
    fs::create_dir_all(&cwd).unwrap();
    fs::create_dir_all(&folder).unwrap();
    let slot = folder.join("slot");
    fs::write(&slot, "data").unwrap();
    let before = slot.metadata().unwrap().modified().unwrap();
    let invoke = |args: &[&str]| {
        let output = Command::new(env!("CARGO_BIN_EXE_save-bridge"))
            .current_dir(&cwd)
            .env("HOME", &root)
            .env("USERPROFILE", &root)
            .env("APPDATA", root.join("roaming"))
            .env("LOCALAPPDATA", root.join("local"))
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{:?}", output);
        String::from_utf8(output.stdout).unwrap()
    };
    let game = root.join("game");
    let dir = game.to_str().unwrap();
    for output in [
        invoke(&["scan", "--dir", dir]),
        invoke(&["verify", "--family", "moutai", "--dir", dir]),
        invoke(&["verify", "--dir", folder.to_str().unwrap()]),
    ] {
        assert!(output.contains("$HOME/game"));
        assert!(!output.contains(root.to_str().unwrap()));
        assert!(output.contains("slots=1"));
    }
    assert!(invoke(&["verify", "--show-paths", "--dir", folder.to_str().unwrap()]).contains(dir));
    let found = root.join("local/larp/data/A/saves/user/container/slot/v1");
    fs::create_dir_all(&found).unwrap();
    fs::write(found.join("0"), "data").unwrap();
    assert!(invoke(&["scan"]).contains("%LOCALAPPDATA%/larp/data profile=A slots=1"));
    for (family, data) in [
        ("funk2", "roaming/Funk-Larp/data"),
        ("funk3", "local/Hustler/data"),
    ] {
        let container = root.join(data).join("A/saves/xuid/scid/container");
        fs::create_dir_all(&container).unwrap();
        fs::write(container.join("blob"), "data").unwrap();
        assert!(invoke(&["verify", "--family", family]).contains("profile=A slots=1"));
    }
    assert!(invoke(&["migrate", "--from", "funk2", "--to", "funk3"]).contains("container/blob"));
    assert_eq!(before, slot.metadata().unwrap().modified().unwrap());
    assert_eq!(fs::read_dir(cwd).unwrap().count(), 0);
    assert_eq!(fs::read_dir(folder).unwrap().count(), 1);
}
