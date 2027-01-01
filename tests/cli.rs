use std::{fs, process::Command};

#[test]
fn read_only_and_private() {
    let temp = tempfile::tempdir().unwrap();
    let root = dunce::canonicalize(temp.path()).unwrap();
    let cwd = root.join("working");
    let folder = root.join("game/saves/A/saves");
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
    assert_eq!(before, slot.metadata().unwrap().modified().unwrap());
    assert_eq!(fs::read_dir(cwd).unwrap().count(), 0);
    assert_eq!(fs::read_dir(folder).unwrap().count(), 1);
}
